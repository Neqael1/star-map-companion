//! Sends requests to the few other servers that this one asks something: over
//! HTTPS only, and with a connection for each.

use std::{fmt::Display, net::SocketAddr, pin::pin, sync::Arc, time::Duration};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    HeaderMap, Request, StatusCode, Uri,
    body::Bytes,
    client::conn::http1,
    header::{self, HeaderValue},
};
use hyper_util::rt::TokioIo;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    select,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore, pki_types::ServerName},
};

/// Shipped builds only speak HTTPS. Tests use stand-ins on this computer, and
/// so does a build with this feature.
const LOCAL_SERVER: bool = cfg!(any(test, feature = "test-discord"));

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);

pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

/// There was no answer that can be read. Why is left out on purpose: it is of
/// little use to whoever reads the log, and must never quote a request.
#[derive(Debug)]
pub struct Unreachable;

impl Display for Unreachable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("no answer")
    }
}

fn unreachable(_: impl Display) -> Unreachable {
    Unreachable
}

/// Send a request whose address has the scheme and host too. An answer may have
/// `limit` bytes. The caller limits the time: dropping this ends the connection.
pub async fn send(mut request: Request<Full<Bytes>>, limit: usize) -> Result<Answer, Unreachable> {
    let url = request.uri().clone();
    let host = url.authority().ok_or(Unreachable)?.as_str();
    let host = HeaderValue::from_str(host).map_err(unreachable)?;
    let path = url.path_and_query().map_or("/", |path| path.as_str());
    *request.uri_mut() = path.parse().map_err(unreachable)?;
    let headers = request.headers_mut();
    headers.insert(header::HOST, host);
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));

    let (mut sender, connection) = http1::handshake(TokioIo::new(connect(&url).await?))
        .await
        .map_err(unreachable)?;
    let mut connection = pin!(connection);
    let mut exchange = pin!(async {
        let response = sender.send_request(request).await.map_err(unreachable)?;
        let (parts, body) = response.into_parts();
        let body = Limited::new(body, limit).collect().await;
        let body = match body {
            Ok(body) => body.to_bytes(),
            // The status alone says enough then.
            Err(_) if !parts.status.is_success() => Bytes::new(),
            Err(_) => return Err(Unreachable),
        };
        Ok(Answer {
            status: parts.status,
            headers: parts.headers,
            body,
        })
    });
    select! {
        answer = &mut exchange => answer,
        // What it has read by then is still on its way to the other one.
        _ = &mut connection => exchange.await,
    }
}

fn is_local(url: &Uri) -> bool {
    LOCAL_SERVER && url.scheme_str() == Some("http") && url.host() == Some("127.0.0.1")
}

/// Whether a stand-in on this computer may be used at this address.
#[cfg(any(test, feature = "test-discord"))]
#[cfg_attr(not(feature = "test-discord"), allow(dead_code))]
pub fn is_stand_in(url: &str) -> bool {
    url.parse().is_ok_and(|url| is_local(&url)) && !url.ends_with('/')
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

async fn connect(url: &Uri) -> Result<Box<dyn Stream>, Unreachable> {
    let secure = !is_local(url);
    let host = url.host().unwrap_or_default();
    let port = url.port_u16().unwrap_or(443);
    let mut addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(unreachable)?
        .collect();
    // Containers often have no IPv6 even where the lookup finds an address.
    addresses.sort_by_key(SocketAddr::is_ipv6);
    let mut stream = None;
    for address in addresses {
        if let Ok(Ok(connected)) = timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
            stream = Some(connected);
            break;
        }
    }
    let stream = stream.ok_or(Unreachable)?;
    if !secure {
        return Ok(Box::new(stream));
    }
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    // Deprecated only for lacking post-quantum key exchange. Keys sent here can
    // be replaced long before anyone could break this one.
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(unreachable)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned()).map_err(unreachable)?;
    let stream = TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await
        .map_err(unreachable)?;
    Ok(Box::new(stream))
}
