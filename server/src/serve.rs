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
pub struct Stay(mpsc::Sender<oneshot::Receiver<Infallible>>);

impl Stay {
    /// The answer is over as soon as the sender of `over` is dropped.
    pub fn until(&self, over: oneshot::Receiver<Infallible>) {
        let _ = self.0.try_send(over);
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
            let over = select! {
                _ = &mut connection => return,
                () = sleep(CONNECTION_TIME) => return,
                Some(over) = asked.recv() => over,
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
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        sync::oneshot,
        task::JoinHandle,
        time::Instant,
    };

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
        let answer = timeout(Duration::from_secs(2), ask(address, GET)).await;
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
        sleep(Duration::from_millis(100)).await;
        let started = std::time::Instant::now();
        stop.send(()).unwrap();
        serving.await.unwrap();
        assert!(slow.await.unwrap().ends_with("done"));
        assert!(started.elapsed() < STOP_TIME + Duration::from_secs(1));
        assert!(TcpStream::connect(address).await.is_err());
    }
}
