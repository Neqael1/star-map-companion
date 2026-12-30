//! Takes connections from the reverse proxy, with limits on how many and how
//! long, and lets the running requests finish when the server stops.

use std::{convert::Infallible, future::Future, net::IpAddr, pin::pin, sync::Arc, time::Duration};

use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use tokio::{
    net::TcpListener,
    select,
    sync::{Semaphore, mpsc, oneshot},
    time::{sleep, timeout},
};

pub const CONNECTIONS: u32 = 512;
const HEADER_TIME: Duration = Duration::from_secs(10);
const HEADER_SIZE: usize = 16 * 1024;
/// For one request from the first byte to the last, whatever it does.
const CONNECTION_TIME: Duration = Duration::from_secs(40);
const STOP_TIME: Duration = Duration::from_secs(4);
/// For the last bytes of an answer that was allowed to take longer.
const CLOSE_TIME: Duration = Duration::from_secs(5);

/// Who opened the connection: normally the reverse proxy.
#[derive(Clone, Copy)]
pub struct Peer(pub IpAddr);

/// Lets a request keep its connection until an answer that never ends by itself
/// is over. The connection doesn't count among the others from then on, so
/// whoever uses this needs a limit of their own.
#[derive(Clone)]
pub struct Stay(mpsc::Sender<Stayed>);

struct Stayed {
    over: oneshot::Receiver<Infallible>,
    /// Its place in that other limit.
    seat: Box<dyn Send>,
}

impl Stay {
    /// The answer is over as soon as the sender of `over` is dropped. `seat` is
    /// kept until the connection is closed, which can be a little later.
    pub fn until(&self, over: oneshot::Receiver<Infallible>, seat: impl Send + 'static) {
        let seat = Box::new(seat);
        let _ = self.0.try_send(Stayed { over, seat });
    }
}

/// Answer requests until `stop`, at most `connections` at once, and then finish
/// those already being worked on.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    connections: u32,
    stop: impl Future<Output = ()>,
) {
    let slots = Arc::new(Semaphore::new(connections as usize));
    // Every connection holds a copy, so the last one to end is noticed.
    let (open, mut all_closed) = mpsc::channel::<Infallible>(1);
    let mut stop = pin!(stop);
    loop {
        // Further connections wait in the system's queue for a free slot.
        let accepting = async {
            let slot = slots.clone().acquire_owned().await;
            (slot, listener.accept().await)
        };
        let (slot, accepted) = select! {
            () = &mut stop => break,
            accepted = accepting => accepted,
        };
        let Ok((stream, peer)) = accepted else {
            // The system may be out of memory or files, which passes.
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (stay, mut asked) = mpsc::channel(1);
        let app = app
            .clone()
            .layer(Extension(Peer(peer.ip())))
            .layer(Extension(Stay(stay)));
        let open = open.clone();
        tokio::spawn(async move {
            let _open = open;
            // One request each: the proxy is close by, and reusing connections
            // would make it send requests into ones that are just closing.
            let connection = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIME)
                .max_buf_size(HEADER_SIZE)
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app));
            let mut connection = pin!(connection);
            let Stayed { over, seat: _seat } = select! {
                _ = &mut connection => return,
                () = sleep(CONNECTION_TIME) => return,
                Some(stayed) = asked.recv() => stayed,
            };
            drop(slot);
            // Whoever doesn't read isn't waited for when it is over.
            let cut_off = async {
                let _ = over.await;
                sleep(CLOSE_TIME).await;
            };
            select! {
                _ = connection => {}
                () = cut_off => {}
            }
        });
    }
    drop((listener, open));
    let _ = timeout(STOP_TIME, all_closed.recv()).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_discord::listen;
    use axum::routing::get;
    use hyper::body::{Body, Bytes, Frame};
    use std::{
        pin::Pin,
        task::{Context, Poll},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        sync::{Notify, oneshot},
        task::JoinHandle,
        time::Instant,
    };

    /// Told when a slow request has begun.
    static BEGAN: Notify = Notify::const_new();

    async fn start(
        connections: u32,
    ) -> (std::net::SocketAddr, oneshot::Sender<()>, JoinHandle<()>) {
        start_on(listen().await, connections).await
    }

    async fn start_on(
        listener: TcpListener,
        connections: u32,
    ) -> (std::net::SocketAddr, oneshot::Sender<()>, JoinHandle<()>) {
        let app = Router::new().route("/", get(async || "ok")).route(
            "/slow",
            get(async || {
                BEGAN.notify_one();
                sleep(Duration::from_secs(1)).await;
                "done"
            }),
        );
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel();
        let serving = serve(listener, app, connections, async {
            let _ = stopped.await;
        });
        (address, stop, tokio::spawn(serving))
    }

    async fn ask(address: std::net::SocketAddr, text: &str) -> String {
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(text.as_bytes()).await.unwrap();
        let mut answer = String::new();
        // A server that has had enough may close the connection the hard way.
        let _ = stream.read_to_string(&mut answer).await;
        answer
    }

    const GET: &str = "GET / HTTP/1.1\r\nHost: a\r\n\r\n";

    #[tokio::test]
    async fn a_connection_carries_one_request() {
        let (address, _stop, _) = start(5).await;
        let answer = ask(address, &format!("{GET}{GET}")).await;
        assert_eq!(answer.matches("HTTP/1.1 200").count(), 1, "{answer}");
        assert!(answer.contains("connection: close"), "{answer}");
    }

    #[tokio::test]
    async fn a_body_nobody_wants_takes_up_no_connection() {
        let (address, _stop, _) = start(1).await;
        let slow = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 100\r\n\r\n{";
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(slow.as_bytes()).await.unwrap();
        // The only connection is free again although the client keeps its end.
        let answer = timeout(Duration::from_secs(10), ask(address, GET)).await;
        assert!(answer.unwrap().ends_with("ok"));
    }

    // The paused clock jumps ahead whenever everything waits for it.
    #[tokio::test(start_paused = true)]
    async fn headers_that_never_end_are_cut_off() {
        let (address, _stop, _) = start(5).await;
        let started = Instant::now();
        let answer = ask(address, "GET / HTTP/1.1\r\nHost: a\r\n").await;
        assert!(!answer.contains("200"), "{answer}");
        assert!(started.elapsed() <= HEADER_TIME + Duration::from_secs(1));
    }

    #[tokio::test]
    async fn headers_that_are_too_large_are_refused() {
        let (address, _stop, _) = start(5).await;
        let large = "x".repeat(HEADER_SIZE);
        let request = format!("GET / HTTP/1.1\r\nHost: a\r\nX: {large}\r\n\r\n");
        assert!(!ask(address, &request).await.contains("200"));
    }

    #[tokio::test]
    async fn connections_beyond_the_limit_wait_their_turn() {
        let (address, _stop, _) = start(2).await;
        let first = TcpStream::connect(address).await.unwrap();
        let _second = TcpStream::connect(address).await.unwrap();
        sleep(Duration::from_millis(50)).await;
        let third = tokio::spawn(async move { ask(address, GET).await });
        sleep(Duration::from_millis(200)).await;
        assert!(!third.is_finished());
        drop(first);
        assert!(third.await.unwrap().ends_with("ok"));
    }

    #[tokio::test]
    async fn stopping_finishes_running_requests_but_waits_for_nobody_else() {
        // Not one of the ports the other tests share, or one of them could take
        // it over and answer in the end.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (address, stop, serving) = start_on(listener, 5).await;
        let slow =
            tokio::spawn(
                async move { ask(address, "GET /slow HTTP/1.1\r\nHost: a\r\n\r\n").await },
            );
        let _idle = TcpStream::connect(address).await.unwrap();
        BEGAN.notified().await;
        let started = std::time::Instant::now();
        stop.send(()).unwrap();
        serving.await.unwrap();
        assert!(slow.await.unwrap().ends_with("done"));
        assert!(started.elapsed() < STOP_TIME + Duration::from_secs(1));
        assert!(TcpStream::connect(address).await.is_err());
    }

    /// Answers without an end, larger than any buffer.
    struct Endless {
        address: std::net::SocketAddr,
        stop: oneshot::Sender<()>,
        serving: JoinHandle<()>,
        /// Closed to end them.
        going: Arc<Semaphore>,
        seats: Arc<Semaphore>,
    }

    struct Pieces(mpsc::Receiver<Bytes>);

    impl Body for Pieces {
        type Data = Bytes;
        type Error = Infallible;
        fn poll_frame(
            mut self: Pin<&mut Self>,
            context: &mut Context,
        ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
            let piece = self.0.poll_recv(context);
            piece.map(|piece| piece.map(|piece| Ok(Frame::data(piece))))
        }
    }

    const SEATS: usize = 3;

    impl Endless {
        async fn start(connections: u32) -> Self {
            let going = Arc::new(Semaphore::new(0));
            let seats = Arc::new(Semaphore::new(SEATS));
            let (end, free) = (going.clone(), seats.clone());
            let endless = async move |Extension(stay): Extension<Stay>| {
                let (running, over) = oneshot::channel();
                stay.until(over, free.clone().try_acquire_owned().unwrap());
                let (sender, pieces) = mpsc::channel(1);
                let end = end.clone();
                tokio::spawn(async move {
                    let _running = running;
                    let piece = Bytes::from(vec![b'x'; 100_000]);
                    let writing = async { while sender.send(piece.clone()).await.is_ok() {} };
                    select! {
                        () = writing => {}
                        _ = end.acquire() => {}
                    }
                });
                axum::body::Body::new(Pieces(pieces))
            };
            let app = Router::new()
                .route("/", get(async || "ok"))
                .route("/endless", get(endless));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (stop, stopped) = oneshot::channel();
            let (end, connections) = (going.clone(), connections);
            let serving = tokio::spawn(serve(listener, app, connections, async move {
                let _ = stopped.await;
                end.close();
            }));
            Self {
                address,
                stop,
                serving,
                going,
                seats,
            }
        }

        /// Ask for one, and read only its beginning.
        async fn open(&self) -> TcpStream {
            let mut stream = TcpStream::connect(self.address).await.unwrap();
            let request = b"GET /endless HTTP/1.1\r\nHost: a\r\n\r\n";
            stream.write_all(request).await.unwrap();
            stream.read_exact(&mut [0; 1000]).await.unwrap();
            stream
        }

        async fn all_seats_are_free_within(&self, time: Duration) {
            let all = self.seats.acquire_many(SEATS as u32);
            drop(timeout(time, all).await.expect("a seat is still taken"));
        }
    }

    #[tokio::test]
    async fn whoever_stops_reading_keeps_a_seat_until_cut_off_and_nobody_else_waits() {
        let endless = Endless::start(1).await;
        let _stuck = [endless.open().await, endless.open().await];
        assert!(ask(endless.address, GET).await.ends_with("ok"));
        let started = Instant::now();
        endless.going.close();
        // The connections are still there, so they still count.
        sleep(Duration::from_secs(1)).await;
        assert_eq!(endless.seats.available_permits(), 1);
        assert!(ask(endless.address, GET).await.ends_with("ok"));
        endless.all_seats_are_free_within(CLOSE_TIME).await;
        assert!(started.elapsed() >= CLOSE_TIME);
    }

    #[tokio::test]
    async fn stopping_does_not_wait_long_for_whoever_does_not_read() {
        let endless = Endless::start(5).await;
        let _stuck = [endless.open().await, endless.open().await];
        let started = Instant::now();
        endless.stop.send(()).unwrap();
        endless.serving.await.unwrap();
        assert!(started.elapsed() < STOP_TIME + Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_client_that_hangs_up_or_only_half_gives_its_seat_back() {
        let endless = Endless::start(1).await;
        drop(endless.open().await);
        let soon = Duration::from_secs(2);
        endless.all_seats_are_free_within(soon).await;
        // Says that nothing more comes from it, but goes on reading.
        let mut half = endless.open().await;
        half.shutdown().await.unwrap();
        let reading = tokio::spawn(async move {
            let mut piece = vec![0; 100_000];
            while half.read(&mut piece).await.is_ok_and(|count| count > 0) {}
        });
        endless.all_seats_are_free_within(soon).await;
        reading.await.unwrap();
        assert!(ask(endless.address, GET).await.ends_with("ok"));
    }
}
