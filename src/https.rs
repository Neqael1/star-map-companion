//! The small HTTPS client behind updates and the community: one connection per
//! request, redirects left to the caller, and limits on size and waiting.
use std::{
    error::Error,
    io,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

use http_body_util::BodyExt;
use hyper::{
    Request, Response, Uri,
    body::{Body, Incoming},
    client::conn::http1,
    header::{self, HeaderValue},
};
use hyper_util::rt::TokioIo;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::oneshot,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore, pki_types::ServerName},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// For a TLS handshake, response headers, or the next piece of a body.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

type Problem = Box<dyn Error + Send + Sync>;

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// Look up `host` on a thread of its own. The runtime waits for its own
/// lookups when it shuts down, so a dead network would hold up quitting.
async fn resolve(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let (reply, answer) = oneshot::channel();
    let host = host.to_owned();
    std::thread::Builder::new()
        .name("address-lookup".into())
        .spawn(move || {
            let found = (host.as_str(), port).to_socket_addrs();
            let _ = reply.send(found.map(Iterator::collect));
        })?;
    answer.await.map_err(io::Error::other)?
}

async fn connect(url: &Uri) -> Result<Box<dyn Stream>, Problem> {
    let host = url.host().unwrap_or_default();
    let secure = url.scheme_str() == Some("https");
    let port = url.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let mut addresses = timeout(STALL_TIMEOUT, resolve(host, port)).await??;
    if !secure {
        // Unencrypted requests never leave this computer, whatever the caller allows.
        addresses.retain(|address| address.ip().is_loopback());
    }
    // Home networks with broken IPv6 are more common than ones without IPv4.
    addresses.sort_by_key(SocketAddr::is_ipv6);
    let mut stream = None;
    for address in addresses {
        if let Ok(Ok(connected)) = timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
            stream = Some(connected);
            break;
        }
    }
    let stream = stream.ok_or("no address answered")?;
    if !secure {
        return Ok(Box::new(stream));
    }
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    // Deprecated only for lacking post-quantum key exchange. That guards
    // against recordings being read many years from now, when nothing sent here
    // is still secret: updates are public and sign-ins can be ended.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned())?;
    let connecting = TlsConnector::from(Arc::new(config)).connect(name, stream);
    Ok(Box::new(timeout(STALL_TIMEOUT, connecting).await??))
}

/// Send `request` to `url`, which must be absolute. Redirects are not followed.
pub async fn send<B>(url: &Uri, request: Request<B>) -> Result<Response<Incoming>, Problem>
where
    B: Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Problem>,
{
    send_within(url, request, STALL_TIMEOUT).await
}

/// The same for a request that is long or takes the server long: `patience` is
/// for sending it and waiting for the first word of the answer.
pub async fn send_within<B>(
    url: &Uri,
    mut request: Request<B>,
    patience: Duration,
) -> Result<Response<Incoming>, Problem>
where
    B: Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Problem>,
{
    let host = url.authority().ok_or("no host")?.as_str();
    *request.uri_mut() = url
        .path_and_query()
        .map_or("/", |path| path.as_str())
        .parse()?;
    let headers = request.headers_mut();
    headers.insert(header::HOST, HeaderValue::from_str(host)?);
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_static("star-map-companion"),
    );
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    let stream = connect(url).await?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(connection);
    Ok(timeout(patience, sender.send_request(request)).await??)
}

pub enum BodyError<E> {
    Broken,
    TooLarge,
    /// `take` returned this.
    Refused(E),
}

/// Pass each piece of a response to `take`, refusing to read beyond `limit`.
pub async fn read_body<E>(
    response: Response<Incoming>,
    limit: u64,
    mut take: impl FnMut(&[u8]) -> Result<(), E>,
) -> Result<u64, BodyError<E>> {
    let mut body = response.into_body();
    let mut received = 0;
    while let Some(frame) = timeout(STALL_TIMEOUT, body.frame())
        .await
        .map_err(|_| BodyError::Broken)?
    {
        let frame = frame.map_err(|_| BodyError::Broken)?;
        let Some(piece) = frame.data_ref() else {
            continue;
        };
        received += piece.len() as u64;
        if received > limit {
            return Err(BodyError::TooLarge);
        }
        take(piece).map_err(BodyError::Refused)?;
    }
    Ok(received)
}
