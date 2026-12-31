//! A small stand-in for the game, which says what a test wants.
use std::{
    collections::HashMap,
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use hyper::{
    HeaderMap, Response, StatusCode,
    body::{Body, Bytes, Incoming},
    header::{CONTENT_TYPE, HeaderValue},
    server::conn::http2,
    service::service_fn,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message;
use tokio::{
    net::TcpListener,
    sync::mpsc,
    task::AbortHandle,
    time::{sleep, timeout},
};

use super::{Frame, TELEMETRY_METHOD};

type Piece = hyper::body::Frame<Bytes>;

struct Pieces(mpsc::UnboundedReceiver<Piece>);

impl Body for Pieces {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Piece, io::Error>>> {
        self.0.poll_recv(context).map(|piece| piece.map(Ok))
    }
}

#[derive(Default)]
struct Script {
    /// The answer to a new stream instead of one, with its HTTP status.
    refusal: Option<(u16, &'static str)>,
    streams: Vec<mpsc::UnboundedSender<Piece>>,
    connections: Vec<AbortHandle>,
    opened: usize,
}

pub struct Game {
    pub port: u16,
    script: Arc<Mutex<Script>>,
}

impl Game {
    /// Listens for the passphrase "open sesame" on a free port.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = Arc::new(Mutex::new(Script::default()));
        let known = script.clone();
        tokio::spawn(async move {
            while let Ok((connection, _)) = listener.accept().await {
                let script = known.clone();
                let answer = service_fn(move |request| {
                    let answer = answer(&script, &request);
                    async { Ok::<_, io::Error>(answer) }
                });
                let serving = http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(connection), answer);
                let task = tokio::spawn(async move { drop(serving.await) });
                let mut script = known.lock().unwrap();
                script.connections.push(task.abort_handle());
            }
        });
        Self { port, script }
    }

    pub fn refuse(&self, refusal: Option<(u16, &'static str)>) {
        self.script.lock().unwrap().refusal = refusal;
    }

    pub fn opened(&self) -> usize {
        self.script.lock().unwrap().opened
    }

    /// Streams that the companion hasn't closed.
    pub fn open_streams(&self) -> usize {
        let script = self.script.lock().unwrap();
        let streams = script.streams.iter();
        streams.filter(|stream| !stream.is_closed()).count()
    }

    pub async fn until(&self, open_streams: usize) {
        let waiting = async {
            while self.open_streams() != open_streams {
                sleep(Duration::from_millis(2)).await;
            }
        };
        let waited = timeout(Duration::from_secs(30), waiting).await;
        waited.unwrap_or_else(|_| panic!("never {open_streams} streams"));
    }

    pub fn say(&self, frame: &Frame) {
        self.send(&framed(&frame.encode_to_vec()));
    }

    pub fn send(&self, bytes: &[u8]) {
        for stream in &self.script.lock().unwrap().streams {
            let _ = stream.send(Piece::data(Bytes::copy_from_slice(bytes)));
        }
    }

    /// End every stream, with this status if there is one.
    pub fn end(&self, status: Option<&'static str>) {
        for stream in self.script.lock().unwrap().streams.drain(..) {
            if let Some(status) = status {
                let trailers = HeaderMap::from_iter([(
                    "grpc-status".parse().unwrap(),
                    HeaderValue::from_static(status),
                )]);
                let _ = stream.send(Piece::trailers(trailers));
            }
        }
    }

    /// Break every connection, as a crash does.
    pub fn crash(&self) {
        for connection in self.script.lock().unwrap().connections.drain(..) {
            connection.abort();
        }
    }
}

pub fn framed(payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(payload.len()).unwrap().to_be_bytes();
    [&[0], &length[..], payload].concat()
}

fn answer(script: &Mutex<Script>, request: &hyper::Request<Incoming>) -> Response<Pieces> {
    let mut script = script.lock().unwrap();
    let headers: HashMap<_, _> = (request.headers().iter())
        .map(|(name, value)| (name.as_str(), value.to_str().unwrap()))
        .collect();
    assert_eq!(request.uri().path(), TELEMETRY_METHOD);
    assert_eq!(headers["te"], "trailers");
    assert_eq!(headers["content-type"], "application/grpc");
    let (sender, pieces) = mpsc::unbounded_channel();
    let mut response = Response::new(Pieces(pieces));
    let grpc = HeaderValue::from_static("application/grpc");
    response.headers_mut().insert(CONTENT_TYPE, grpc);
    let mut refusal = script.refusal;
    if headers.get("authorization") != Some(&"Bearer open sesame") {
        refusal = Some((200, "16"));
    }
    if let Some((status, grpc)) = refusal {
        *response.status_mut() = StatusCode::from_u16(status).unwrap();
        let grpc = HeaderValue::from_static(grpc);
        response.headers_mut().insert("grpc-status", grpc);
        return response;
    }
    script.opened += 1;
    script.streams.push(sender);
    response
}
