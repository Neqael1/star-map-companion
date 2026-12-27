//! Finds new releases on GitHub and swaps the program file for a verified new
//! one. The running process carries on: the new version takes over at the next
//! start, or when the player asks for a restart.
//!
//! A download is only installed if it came over HTTPS from GitHub, matches the
//! size and SHA-256 GitHub's API reports for it, and runs as the version it
//! claims to be. The replaced program stays beside the new one as `.previous`.
use std::{
    env,
    fmt::Display,
    fs::{self, File},
    io::{self, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    http::{StatusCode, Uri, header},
    routing::{get, post},
};
use http_body_util::{BodyExt, Empty};
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    client::conn::http1,
};
use hyper_util::rt::TokioIo;
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::{Mutex as AsyncMutex, Notify, OwnedMutexGuard},
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore, pki_types::ServerName},
};

use crate::settings;

const REPOSITORY: &str = "Neqael1/star-map-companion";
/// `--version` prints this and the version. An older companion compares the
/// whole line before it installs a newer one, so it must never change.
const VERSION_LINE: &str = "Star Map Companion";
const RUNNING: &str = env!("CARGO_PKG_VERSION");
/// Set for the new process by a restart, to the Unix time of that restart.
const RESTARTED: &str = "STAR_MAP_RESTARTED";
/// Shipped builds only speak HTTPS to GitHub. Tests use a server on this
/// computer, and so does a build with this feature.
const LOCAL_SERVER: bool = cfg!(any(test, feature = "test-update-server"));

const FIRST_CHECK: Duration = Duration::from_secs(20);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// After a check that could not reach GitHub, for example before Wi-Fi is up.
const RETRY_AFTER: Duration = Duration::from_secs(30 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// For a TLS handshake, response headers, or the next piece of a download.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const CHECK_TIMEOUT: Duration = Duration::from_secs(45);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Generous, because antivirus software may scan the new program first.
const RUN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long to wait for a copy on another port that is installing.
const LOCK_TIMEOUT: Duration = Duration::from_secs(120);
const REDIRECTS: usize = 5;
const RELEASE_LIMIT: u64 = 2 * 1024 * 1024;
const PACKAGE_LIMIT: u64 = 256 * 1024 * 1024;
const PROGRAM_LIMIT: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u32, u32, u32);

impl Version {
    /// Only plain `1.2.3` or `v1.2.3`. Anything else, such as a release
    /// candidate, is never offered.
    fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten()
        });
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl Display for Version {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The package this build is released in, without its file extension.
fn package_name(version: Version) -> Option<String> {
    let platform = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x86_64"
    } else if cfg!(all(windows, target_arch = "x86_64")) {
        "windows-x64"
    } else {
        return None;
    };
    Some(format!("star-map-companion-{version}-{platform}"))
}

const PACKAGE_EXTENSION: &str = if cfg!(windows) { "zip" } else { "tar.gz" };
const PROGRAM: &str = if cfg!(windows) {
    "star-map-companion.exe"
} else {
    "star-map-companion"
};

#[derive(Debug)]
enum Failure {
    /// Worth another try at the next check, for example because GitHub could
    /// not be reached. Only worth mentioning to a player who asked.
    Later(String),
    /// This download must not be installed, however often it is fetched.
    Refused(String),
    /// Something on this computer got in the way.
    Local(String),
}

impl Failure {
    fn into_message(self) -> String {
        match self {
            Self::Later(message) | Self::Refused(message) | Self::Local(message) => message,
        }
    }
}

fn unreachable(_: impl Display) -> Failure {
    Failure::Later(
        "Could not reach GitHub to update. Check the internet connection and try again.".into(),
    )
}

fn local(what: &'static str) -> impl Fn(io::Error) -> Failure {
    move |error| Failure::Local(format!("Could not {what}: {error}"))
}

#[derive(Deserialize)]
struct ReleaseAnswer {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<AssetAnswer>,
}

#[derive(Deserialize)]
struct AssetAnswer {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Clone, Debug)]
struct Package {
    url: Uri,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug)]
struct Release {
    version: Version,
    /// The download for this computer, or why there is none to install.
    package: Result<Package, String>,
}

impl Release {
    fn read(answer: &[u8]) -> Result<Option<Self>, Failure> {
        let answer: ReleaseAnswer = serde_json::from_slice(answer).map_err(unreachable)?;
        if answer.draft || answer.prerelease {
            return Ok(None);
        }
        let Some(version) = Version::parse(&answer.tag_name) else {
            return Ok(None);
        };
        Ok(Some(Self {
            version,
            package: Self::package(version, answer.assets),
        }))
    }

    fn package(version: Version, assets: Vec<AssetAnswer>) -> Result<Package, String> {
        let none = "This release has no download for this computer.";
        let name = package_name(version).ok_or(none)?;
        let name = format!("{name}.{PACKAGE_EXTENSION}");
        let asset = assets
            .into_iter()
            .find(|asset| asset.name == name)
            .ok_or(none)?;
        let sha256 = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .filter(|digest| digest.len() == 64)
            .filter(|digest| digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or("GitHub has no checksum for this release, so it can't be installed safely.")?
            .to_ascii_lowercase();
        if asset.size == 0 || asset.size > PACKAGE_LIMIT {
            return Err("This release's download has an unexpected size.".into());
        }
        let url = asset
            .browser_download_url
            .parse()
            .ok()
            .filter(from_github)
            .ok_or("This release's download isn't on GitHub.")?;
        Ok(Package {
            url,
            size: asset.size,
            sha256,
        })
    }
}

/// HTTPS on GitHub's own hosts. Release files redirect to a subdomain of
/// `githubusercontent.com` that has changed before, so any of those will do.
fn from_github(url: &Uri) -> bool {
    let Some(host) = url.host() else { return false };
    if LOCAL_SERVER && url.scheme_str() == Some("http") && host == "127.0.0.1" {
        return true;
    }
    url.scheme_str() == Some("https")
        && url.port_u16().is_none_or(|port| port == 443)
        && (matches!(host, "github.com" | "api.github.com")
            || host.ends_with(".githubusercontent.com"))
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

async fn connect(url: &Uri) -> Result<Box<dyn Stream>, Failure> {
    let host = url.host().unwrap_or_default();
    let secure = url.scheme_str() == Some("https");
    let port = url.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let mut addresses: Vec<SocketAddr> =
        timeout(STALL_TIMEOUT, tokio::net::lookup_host((host, port)))
            .await
            .map_err(unreachable)?
            .map_err(unreachable)?
            .collect();
    // Home networks with broken IPv6 are more common than ones without IPv4.
    addresses.sort_by_key(SocketAddr::is_ipv6);
    let mut stream = None;
    for address in addresses {
        if let Ok(Ok(connected)) = timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await {
            stream = Some(connected);
            break;
        }
    }
    let stream = stream.ok_or_else(|| unreachable("no address answered"))?;
    if !secure {
        return Ok(Box::new(stream));
    }
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    // Deprecated only for lacking post-quantum key exchange, which protects
    // secrets. Everything sent and received here is public.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(unreachable)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned()).map_err(unreachable)?;
    let connecting = TlsConnector::from(Arc::new(config)).connect(name, stream);
    let stream = timeout(STALL_TIMEOUT, connecting)
        .await
        .map_err(unreachable)?
        .map_err(unreachable)?;
    Ok(Box::new(stream))
}

/// Request `url`, following redirects that stay on GitHub.
async fn fetch(url: &Uri, accept: &str) -> Result<Response<Incoming>, Failure> {
    let mut url = url.clone();
    for _ in 0..=REDIRECTS {
        if !from_github(&url) {
            return Err(Failure::Refused(
                "The update was sent to an address that isn't GitHub's, so it was stopped.".into(),
            ));
        }
        let stream = connect(&url).await?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(unreachable)?;
        tokio::spawn(connection);
        let host = url.authority().map_or("", |authority| authority.as_str());
        let path = url.path_and_query().map_or("/", |path| path.as_str());
        let request = Request::get(path)
            .header(header::HOST, host)
            .header(header::USER_AGENT, "star-map-companion")
            .header(header::ACCEPT, accept)
            .header(header::CONNECTION, "close")
            .body(Empty::<Bytes>::new())
            .map_err(unreachable)?;
        let response = timeout(STALL_TIMEOUT, sender.send_request(request))
            .await
            .map_err(unreachable)?
            .map_err(unreachable)?;
        let status = response.status();
        if status == StatusCode::OK {
            return Ok(response);
        }
        if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
            return Err(Failure::Later(
                "GitHub is limiting requests from this network. Try again later.".into(),
            ));
        }
        if !status.is_redirection() {
            return Err(Failure::Later(format!(
                "GitHub could not answer the update request ({status}). Try again later."
            )));
        }
        url = response
            .headers()
            .get(header::LOCATION)
            .and_then(|location| location.to_str().ok()?.parse().ok())
            .ok_or_else(|| unreachable("redirect without an address"))?;
    }
    Err(unreachable("too many redirects"))
}

/// Pass each piece of a response to `take`, refusing to read beyond `limit`.
async fn read_body(
    response: Response<Incoming>,
    limit: u64,
    mut take: impl FnMut(&[u8]) -> Result<(), Failure>,
) -> Result<u64, Failure> {
    let mut body = response.into_body();
    let mut received = 0;
    while let Some(frame) = timeout(STALL_TIMEOUT, body.frame())
        .await
        .map_err(unreachable)?
    {
        let frame = frame.map_err(unreachable)?;
        let Some(piece) = frame.data_ref() else {
            continue;
        };
        received += piece.len() as u64;
        if received > limit {
            return Err(Failure::Refused(
                "The download is larger than GitHub said it would be, so it was discarded.".into(),
            ));
        }
        take(piece)?;
    }
    Ok(received)
}

async fn find_release(url: &Uri) -> Result<Option<Release>, Failure> {
    let find = async {
        let response = fetch(url, "application/vnd.github+json").await?;
        let mut answer = Vec::new();
        read_body(response, RELEASE_LIMIT, |piece| {
            answer.extend_from_slice(piece);
            Ok(())
        })
        .await?;
        Release::read(&answer)
    };
    timeout(CHECK_TIMEOUT, find).await.map_err(unreachable)?
}

/// Download into `file`, which ends up holding exactly the bytes GitHub's API
/// described or an error is returned.
async fn download(package: &Package, file: &mut File) -> Result<(), Failure> {
    let fetching = async {
        let response = fetch(&package.url, "application/octet-stream").await?;
        let mut hash = Context::new(&SHA256);
        let received = read_body(response, package.size, |piece| {
            hash.update(piece);
            file.write_all(piece).map_err(local("save the update"))
        })
        .await?;
        if received != package.size {
            return Err(unreachable("the download ended early"));
        }
        let sha256: String = hash
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if sha256 != package.sha256 {
            return Err(Failure::Refused(
                "The download does not match GitHub's checksum, so it was discarded.".into(),
            ));
        }
        Ok(())
    };
    timeout(DOWNLOAD_TIMEOUT, fetching)
        .await
        .map_err(unreachable)?
}

const NO_PROGRAM: &str = "The download does not contain the companion, so it was discarded.";

fn unreadable(_: impl Display) -> Failure {
    Failure::Refused("The download could not be unpacked, so it was discarded.".into())
}

/// Copy the one program out of a package. Its path inside the archive only
/// selects it; nothing is ever written to a path taken from the archive.
fn copy_program(mut program: impl Read, size: u64, to: &mut File) -> Result<(), Failure> {
    if size == 0 || size > PROGRAM_LIMIT {
        return Err(unreadable("size"));
    }
    let mut buffer = vec![0; 64 * 1024];
    let mut copied = 0;
    loop {
        let read = program.read(&mut buffer).map_err(unreadable)?;
        if read == 0 {
            break;
        }
        copied += read as u64;
        if copied > size {
            return Err(unreadable("size"));
        }
        to.write_all(&buffer[..read])
            .map_err(local("save the new version"))?;
    }
    if copied != size {
        return Err(unreadable("size"));
    }
    Ok(())
}

#[cfg(any(not(windows), test))]
fn unpack_tar(package: impl Read, wanted: &str, to: &mut File) -> Result<(), Failure> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(package));
    for entry in archive.entries().map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        if entry.path_bytes().as_ref() == wanted.as_bytes() && entry.header().entry_type().is_file()
        {
            let size = entry.size();
            return copy_program(entry, size, to);
        }
    }
    Err(Failure::Refused(NO_PROGRAM.into()))
}

#[cfg(any(windows, test))]
fn unpack_zip(package: impl Read + io::Seek, wanted: &str, to: &mut File) -> Result<(), Failure> {
    let mut archive = zip::ZipArchive::new(package).map_err(unreadable)?;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(unreadable)?;
        // PowerShell has written backslashes into archives before.
        let found = entry
            .name()
            .is_ok_and(|name| name.replace('\\', "/") == wanted);
        if found && entry.is_file() {
            let size = entry.size();
            return copy_program(entry, size, to);
        }
    }
    Err(Failure::Refused(NO_PROGRAM.into()))
}

/// Run a program with `--version` and read the version it reports.
fn version_of(program: &Path, patience: Duration) -> Result<Version, String> {
    let deadline = Instant::now() + patience;
    let mut child = loop {
        let started = Command::new(program)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        match started {
            Ok(child) => break child,
            // Another thread that is starting a program (the browser, say) can
            // hold the freshly written file open for a moment.
            Err(error)
                if error.kind() == io::ErrorKind::ExecutableFileBusy
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(format!("it could not be started ({error})")),
        }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it did not answer in time".into());
            }
        }
    };
    if !status.success() {
        return Err(format!("it stopped with an error ({status})"));
    }
    let mut answer = String::new();
    child
        .stdout
        .take()
        .and_then(|output| output.take(256).read_to_string(&mut answer).ok())
        .ok_or("it gave no answer")?;
    answer
        .trim()
        .strip_prefix(VERSION_LINE)
        .and_then(|version| Version::parse(version.trim_start()))
        .ok_or_else(|| "it is not the companion".into())
}

/// Removes a file again unless it has been moved into place.
struct Temporary(PathBuf);

impl Temporary {
    fn create(path: PathBuf) -> io::Result<(Self, File)> {
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // `create_new` never follows a link left at this path.
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok((Self(path), file))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The program on disk and the names used beside it.
#[derive(Clone, Debug)]
struct Installation {
    program: PathBuf,
    folder: PathBuf,
    /// File name without `.exe`, and `.exe` where there was one.
    stem: String,
    extension: &'static str,
}

impl Installation {
    fn at(program: PathBuf) -> Option<Self> {
        let folder = program.parent()?.to_path_buf();
        let name = program.file_name()?.to_str()?;
        let split = name.len().checked_sub(4).filter(|_| cfg!(windows));
        let (stem, extension) = match split.and_then(|split| name.split_at_checked(split)) {
            Some((stem, end)) if end.eq_ignore_ascii_case(".exe") => (stem, ".exe"),
            _ => (name, ""),
        };
        Some(Self {
            stem: stem.to_owned(),
            extension,
            folder,
            program,
        })
    }

    fn previous(&self) -> PathBuf {
        let Self {
            stem, extension, ..
        } = self;
        self.folder.join(format!("{stem}.previous{extension}"))
    }

    fn temporary(&self, kind: &str) -> PathBuf {
        let Self {
            stem, extension, ..
        } = self;
        self.folder.join(format!("{stem}.update-{kind}{extension}"))
    }

    /// Why this copy must not replace itself, if there is a reason.
    fn problem(&self) -> Option<String> {
        if self.stem.ends_with(".previous") {
            return Some(
                "This is the copy kept from before an update, so it doesn't update itself.".into(),
            );
        }
        let built_here = [".cargo-lock", ".cargo-build-lock", ".fingerprint"]
            .iter()
            .any(|name| self.folder.join(name).exists());
        if cfg!(debug_assertions) && !cfg!(test) || built_here {
            return Some("This is a development build, so it doesn't update itself.".into());
        }
        let probe = self.temporary(&format!("probe-{}", std::process::id()));
        if !self.program.is_file() || Temporary::create(probe).is_err() {
            return Some(format!(
                "The companion can't change its own program file in {}. \
                 Download the new version from the release page.",
                self.folder.display()
            ));
        }
        None
    }

    /// Delete what an interrupted update or a still running old copy left.
    /// Call this only while holding the lock.
    fn clean(&self) {
        let prefix = format!("{}.update-", self.stem);
        let lock = self.temporary("lock");
        for entry in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let leftover = entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix));
            if leftover && entry.path() != lock {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// Put `new` in the program's place. The program it replaces becomes
    /// `.previous`, unless `keep_previous` says that one is still the version
    /// to go back to. On an error the program is as it was.
    fn swap(&self, new: &Path, keep_previous: bool) -> io::Result<()> {
        #[cfg(unix)]
        self.swap_atomically(new, keep_previous)?;
        #[cfg(not(unix))]
        self.swap_by_moving(new, keep_previous)?;
        // Make the new directory entries survive a power cut, where possible.
        #[cfg(unix)]
        if let Ok(folder) = File::open(&self.folder) {
            let _ = folder.sync_all();
        }
        Ok(())
    }

    /// One rename replaces the program, so its path always holds a whole one.
    #[cfg(unix)]
    fn swap_atomically(&self, new: &Path, keep_previous: bool) -> io::Result<()> {
        if !keep_previous {
            let backup = Temporary(self.temporary("backup"));
            let _ = fs::remove_file(&backup.0);
            // Some file systems have no hard links.
            fs::hard_link(&self.program, &backup.0)
                .or_else(|_| fs::copy(&self.program, &backup.0).map(drop))?;
            fs::rename(&backup.0, self.previous())?;
        }
        fs::rename(new, &self.program)
    }

    /// Windows lets a running program be renamed but not replaced or deleted,
    /// so it has to be moved out of the way first and back again on failure.
    #[cfg(any(not(unix), test))]
    fn swap_by_moving(&self, new: &Path, keep_previous: bool) -> io::Result<()> {
        // Another copy may still be running from `.previous`. It can be
        // renamed too, and the next start deletes it.
        let discarded = self.temporary(&format!("old-{}", std::process::id()));
        let previous = self.previous();
        let had_previous = !keep_previous && previous.exists();
        if had_previous {
            rename(&previous, &discarded)?;
        }
        let aside = if keep_previous { &discarded } else { &previous };
        let restore = |error| {
            if had_previous {
                let _ = rename(&discarded, &previous);
            }
            error
        };
        rename(&self.program, aside).map_err(restore)?;
        if let Err(error) = rename(new, &self.program) {
            return Err(match rename(aside, &self.program) {
                Ok(()) => restore(error),
                Err(_) => io::Error::other(format!(
                    "{error}. The program is now at {}; rename it back to {}",
                    aside.display(),
                    self.program.display()
                )),
            });
        }
        let _ = fs::remove_file(discarded);
        Ok(())
    }
}

/// Antivirus software often holds a new file for a moment on Windows.
#[cfg(any(not(unix), test))]
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = if cfg!(windows) { 15 } else { 1 };
    loop {
        tries -= 1;
        match fs::rename(from, to) {
            Err(error) if tries > 0 && error.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(200));
            }
            result => return result,
        }
    }
}

/// Held while anything beside the program changes, so companions on other
/// ports keep out of each other's way. The system lets go of it if we crash.
struct FolderLock {
    #[cfg(unix)]
    path: PathBuf,
    _file: File,
}

impl FolderLock {
    #[cfg(unix)]
    fn take(installation: &Installation) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let path = installation.temporary("lock");
        loop {
            let file = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)?;
            file.try_lock()?;
            // The last holder deletes the file. If it did so after we opened
            // it, our lock is on a file nobody else can see.
            let ours = file.metadata()?;
            if fs::metadata(&path)
                .is_ok_and(|now| (now.dev(), now.ino()) == (ours.dev(), ours.ino()))
            {
                return Ok(Self { path, _file: file });
            }
        }
    }

    #[cfg(windows)]
    fn take(installation: &Installation) -> io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        // Sharing nothing makes a second opener fail, even in this process.
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(installation.temporary("lock"))?;
        Ok(Self { _file: file })
    }

    #[cfg(not(any(unix, windows)))]
    fn take(_: &Installation) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(unix)]
impl Drop for FolderLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Current,
    Available,
    Downloading,
    Installed,
    Failed,
    Off,
}

struct State {
    phase: Phase,
    latest: Option<Version>,
    message: Option<String>,
    /// Why this copy can't replace itself.
    blocked: Option<String>,
    /// Why the latest release can't be installed by any copy.
    unusable: Option<String>,
    /// What this process has put in place, or found there.
    installed: Option<Version>,
    /// Checksum of a download that must not be fetched again unasked.
    refused: Option<String>,
}

#[derive(Serialize)]
struct Status {
    version: String,
    state: Phase,
    latest: Option<String>,
    url: Option<String>,
    message: Option<String>,
    automatic: bool,
    can_install: bool,
}

type StatusAnswer = (StatusCode, Json<Status>);

enum Outcome {
    Installed(Version),
    /// The player turned automatic updates off during the download.
    Cancelled,
}

#[derive(Clone)]
pub struct Updater(Arc<Inner>);

struct Inner {
    running: Option<Version>,
    latest_url: Uri,
    settings: Option<PathBuf>,
    installation: Option<Installation>,
    state: Mutex<State>,
    /// Held by a check, an installation, and for good by a restart.
    busy: Arc<AsyncMutex<()>>,
    restart: Notify,
}

impl Updater {
    /// Call this at the start: once the program file is replaced, Linux no
    /// longer reports a usable path for the running one.
    pub fn new() -> Self {
        let program = env::current_exe().ok().map(|path| {
            // Replace the real file rather than a link to it. Windows paths
            // are only resolved when needed, as that makes them unusual.
            if cfg!(unix) || path.is_symlink() {
                path.canonicalize().unwrap_or(path)
            } else {
                path
            }
        });
        let off = env::var_os("STAR_MAP_NO_UPDATE")
            .is_some_and(|value| !value.is_empty() && value != "0");
        let mut latest = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
        if LOCAL_SERVER && let Ok(url) = env::var("STAR_MAP_UPDATE_URL") {
            latest = url;
        }
        Self::with(
            Version::parse(RUNNING),
            latest.parse().unwrap_or_default(),
            settings::settings_path(),
            program,
            off,
        )
    }

    fn with(
        running: Option<Version>,
        latest_url: Uri,
        settings: Option<PathBuf>,
        program: Option<PathBuf>,
        off: bool,
    ) -> Self {
        let installation = program.and_then(Installation::at);
        Self(Arc::new(Inner {
            running,
            latest_url,
            settings,
            state: Mutex::new(State {
                phase: if off { Phase::Off } else { Phase::Current },
                latest: None,
                message: off.then(|| "Updates are turned off by STAR_MAP_NO_UPDATE.".into()),
                blocked: if off {
                    None
                } else {
                    blocked(installation.as_ref())
                },
                unusable: None,
                installed: None,
                refused: None,
            }),
            installation,
            busy: Arc::default(),
            restart: Notify::new(),
        }))
    }

    /// Check now and then for as long as the companion runs.
    pub fn start(&self) {
        if self.is_off() {
            return;
        }
        let updater = self.clone();
        tokio::spawn(async move {
            if let Some(installation) = updater.0.installation.clone()
                && updater.state().blocked.is_none()
            {
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(_lock) = FolderLock::take(&installation) {
                        installation.clean();
                    }
                })
                .await;
            }
            tokio::time::sleep(FIRST_CHECK).await;
            loop {
                let wait = updater.check(false).await;
                tokio::time::sleep(wait).await;
            }
        });
    }

    /// Only for the desktop: a paired phone must not change this computer.
    pub fn routes<S: Clone + Send + Sync + 'static>(&self) -> Router<S> {
        Router::new()
            .route("/api/update", get(status).put(configure))
            .route("/api/update/check", post(check))
            .route("/api/update/install", post(install))
            .route("/api/update/restart", post(restart))
            .layer(Extension(self.clone()))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_off(&self) -> bool {
        self.state().phase == Phase::Off
    }

    fn is_downloading(&self) -> bool {
        self.state().phase == Phase::Downloading
    }

    fn automatic(&self) -> bool {
        self.0.settings.as_deref().is_none_or(settings::auto_update)
    }

    fn status(&self) -> Status {
        let automatic = self.automatic();
        let state = self.state();
        let why_not = state.blocked.as_ref().or(state.unusable.as_ref());
        Status {
            version: RUNNING.into(),
            state: state.phase,
            latest: state.latest.map(|version| version.to_string()),
            url: state
                .latest
                .map(|version| format!("https://github.com/{REPOSITORY}/releases/tag/v{version}")),
            message: state
                .message
                .as_ref()
                .or(why_not.filter(|_| state.phase == Phase::Available))
                .cloned(),
            automatic,
            can_install: state.phase != Phase::Off && why_not.is_none(),
        }
    }

    /// Whether anything newer than both this process and what it has already
    /// installed is out. Records the answer for the page.
    fn record(&self, found: Option<&Release>) -> bool {
        let mut state = self.state();
        state.message = None;
        state.latest = found.map(|release| release.version);
        state.unusable = found.and_then(|release| release.package.clone().err());
        let newer = self.0.running.is_some()
            && state.latest > self.0.running
            && state.latest > state.installed;
        if newer {
            state.phase = Phase::Available;
        } else {
            settle(&mut state, Phase::Current);
        }
        newer
    }

    /// Look for a release, and start installing it if that is automatic.
    /// Returns how long to wait before the next look.
    async fn check(&self, asked: bool) -> Duration {
        let busy = loop {
            if self.is_downloading() {
                return CHECK_EVERY;
            }
            if let Ok(busy) = self.0.busy.clone().try_lock_owned() {
                break busy;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        self.look_again_at_folder().await;
        match find_release(&self.0.latest_url).await {
            Ok(found) => {
                if self.record(found.as_ref())
                    && let Some(release) = found
                {
                    self.install_automatically(release, busy);
                }
                CHECK_EVERY
            }
            Err(failure) => {
                if asked {
                    let mut state = self.state();
                    settle(&mut state, Phase::Failed);
                    state.message = Some(failure.into_message());
                }
                RETRY_AFTER
            }
        }
    }

    async fn look_again_at_folder(&self) {
        let installation = self.0.installation.clone();
        let blocked = tokio::task::spawn_blocking(move || blocked(installation.as_ref())).await;
        if let Ok(blocked) = blocked {
            self.state().blocked = blocked;
        }
    }

    fn install_automatically(&self, release: Release, busy: OwnedMutexGuard<()>) {
        let Ok(package) = &release.package else {
            return;
        };
        if !self.automatic() {
            return;
        }
        {
            let mut state = self.state();
            if state.blocked.is_some() || state.refused.as_ref() == Some(&package.sha256) {
                return;
            }
            state.phase = Phase::Downloading;
        }
        let updater = self.clone();
        tokio::spawn(async move { updater.finish_install(release, true, busy).await });
    }

    /// Fetch the release again, as the last look may be hours old, and install it.
    async fn install_now(self, busy: OwnedMutexGuard<()>) {
        match find_release(&self.0.latest_url).await {
            Ok(Some(release)) if self.record(Some(&release)) => {
                self.state().phase = Phase::Downloading;
                self.finish_install(release, false, busy).await;
            }
            Ok(found) => _ = self.record(found.as_ref()),
            Err(failure) => {
                let mut state = self.state();
                settle(&mut state, Phase::Failed);
                state.message = Some(failure.into_message());
            }
        }
    }

    async fn finish_install(&self, release: Release, automatic: bool, _busy: OwnedMutexGuard<()>) {
        let result = self.install(&release, automatic).await;
        let mut state = self.state();
        state.message = None;
        match result {
            Ok(Outcome::Installed(version)) => {
                state.installed = Some(version);
                state.latest = state.latest.max(Some(version));
                state.phase = Phase::Installed;
            }
            Ok(Outcome::Cancelled) => settle(&mut state, Phase::Available),
            // Try again at the next check without bothering the player.
            Err(Failure::Later(_)) if automatic => settle(&mut state, Phase::Available),
            Err(failure) => {
                if let (Failure::Refused(_), Ok(package)) = (&failure, &release.package) {
                    state.refused = Some(package.sha256.clone());
                }
                settle(&mut state, Phase::Failed);
                state.message = Some(failure.into_message());
            }
        }
    }

    async fn install(&self, release: &Release, automatic: bool) -> Result<Outcome, Failure> {
        let package = release.package.clone().map_err(Failure::Refused)?;
        let installation =
            self.0.installation.clone().ok_or_else(|| {
                Failure::Local("Could not find the companion's program file.".into())
            })?;
        let (running, wanted) = (self.0.running, release.version);

        // Another copy may have updated the program since this one started, or
        // be doing so now.
        let deadline = Instant::now() + LOCK_TIMEOUT;
        let lock = loop {
            match FolderLock::take(&installation) {
                Ok(lock) => break lock,
                Err(_) if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                Err(_) => {
                    return Err(Failure::Later(
                        "Another copy of the companion is updating. Try again in a moment.".into(),
                    ));
                }
            }
        };
        let place = installation.clone();
        let on_disk = blocking(move || {
            place.clean();
            version_of(&place.program, RUN_TIMEOUT).map_err(|reason| {
                Failure::Local(format!(
                    "Could not check the installed companion: {reason}."
                ))
            })
        })
        .await?;
        if on_disk >= wanted {
            return Ok(Outcome::Installed(on_disk));
        }

        let (downloaded, mut file) = Temporary::create(installation.temporary("download"))
            .map_err(local("save the update"))?;
        download(&package, &mut file).await?;
        if automatic && !self.automatic() {
            return Ok(Outcome::Cancelled);
        }
        // Once this starts it finishes, even if the player quits meanwhile.
        blocking(move || {
            let _held = (lock, downloaded);
            let new = unpack(&installation, file, wanted)?;
            // `.previous` stays the version this process runs until a restart.
            installation
                .swap(&new.0, Some(on_disk) != running)
                .map_err(local("put the new version in place"))?;
            Ok(Outcome::Installed(wanted))
        })
        .await
    }

    /// Resolves when the player asks to restart into an installed version.
    pub async fn restart_requested(&self) {
        self.0.restart.notified().await;
    }

    /// Become the new version. Returns only if that failed.
    pub fn relaunch(&self, port: u16) -> io::Error {
        let mut failure = io::Error::from(io::ErrorKind::NotFound);
        let Some(installation) = &self.0.installation else {
            return failure;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        for program in [installation.program.clone(), installation.previous()] {
            let mut command = Command::new(program);
            command
                .args(env::args_os().skip(1))
                .env(RESTARTED, now.to_string())
                .env("STAR_MAP_PORT", port.to_string());
            // Keeps the process id, so a service manager doesn't notice.
            #[cfg(unix)]
            {
                failure = std::os::unix::process::CommandExt::exec(&mut command);
            }
            #[cfg(not(unix))]
            match command.spawn() {
                Ok(_) => std::process::exit(0),
                Err(error) => failure = error,
            }
        }
        failure
    }
}

/// Go back to the phase that applies when nothing is under way: a version that
/// is already in place stays worth restarting for.
fn settle(state: &mut State, otherwise: Phase) {
    if state.installed.is_some() {
        state.phase = Phase::Installed;
        state.latest = state.installed;
    } else {
        state.phase = otherwise;
    }
}

fn blocked(installation: Option<&Installation>) -> Option<String> {
    if package_name(Version(0, 0, 0)).is_none() {
        return Some("There are no downloads for this kind of computer.".into());
    }
    match installation {
        Some(installation) => installation.problem(),
        None => Some("Could not find the companion's program file.".into()),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err(Failure::Local("The update stopped unexpectedly.".into())))
}

/// Unpack a verified package beside the program and try the result out.
fn unpack(
    installation: &Installation,
    mut package: File,
    wanted: Version,
) -> Result<Temporary, Failure> {
    io::Seek::rewind(&mut package).map_err(local("read the update"))?;
    let (new, mut file) =
        Temporary::create(installation.temporary("new")).map_err(local("save the new version"))?;
    let path = format!("{}/{PROGRAM}", package_name(wanted).unwrap_or_default());
    #[cfg(windows)]
    unpack_zip(package, &path, &mut file)?;
    #[cfg(not(windows))]
    unpack_tar(package, &path, &mut file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode =
            fs::metadata(&installation.program).map_or(0, |program| program.permissions().mode());
        file.set_permissions(fs::Permissions::from_mode(mode & 0o777 | 0o700))
            .map_err(local("save the new version"))?;
    }
    file.sync_all().map_err(local("save the new version"))?;
    drop(file);
    match version_of(&new.0, RUN_TIMEOUT) {
        Ok(version) if version == wanted => Ok(new),
        Ok(version) => Err(Failure::Refused(format!(
            "The download for version {wanted} is really version {version}, so it was discarded."
        ))),
        Err(reason) => Err(Failure::Refused(format!(
            "Version {wanted} doesn't run on this computer, so it was not installed: {reason}."
        ))),
    }
}

/// Whether this process was started by an update restart. The time keeps a
/// program that inherited the variable, such as the browser, from passing it
/// on to a later launch.
pub fn restarted() -> bool {
    let at = env::var(RESTARTED)
        .ok()
        .and_then(|value| value.parse().ok())
        .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds));
    at.and_then(|at| at.elapsed().ok())
        .is_some_and(|elapsed| elapsed < Duration::from_secs(60))
}

/// What `--version` prints.
pub fn version_line() -> String {
    format!("{VERSION_LINE} {RUNNING}")
}

async fn status(Extension(updater): Extension<Updater>) -> Json<Status> {
    Json(updater.status())
}

async fn check(Extension(updater): Extension<Updater>) -> Json<Status> {
    if !updater.is_off() {
        updater.check(true).await;
    }
    Json(updater.status())
}

/// Answers at once; the page follows `downloading` through `GET /api/update`.
async fn install(Extension(updater): Extension<Updater>) -> Json<Status> {
    if !updater.is_off()
        && let Ok(busy) = updater.0.busy.clone().try_lock_owned()
    {
        updater.look_again_at_folder().await;
        let blocked = updater.state().blocked.clone();
        if let Some(reason) = blocked {
            updater.state().message = Some(reason);
        } else {
            {
                let mut state = updater.state();
                state.phase = Phase::Downloading;
                state.message = None;
            }
            tokio::spawn(updater.clone().install_now(busy));
        }
    }
    Json(updater.status())
}

#[derive(Deserialize)]
struct UpdateRequest {
    automatic: bool,
}

async fn configure(
    Extension(updater): Extension<Updater>,
    Json(request): Json<UpdateRequest>,
) -> Result<Json<Status>, crate::ApiError> {
    let saved = match &updater.0.settings {
        Some(file) => settings::set_auto_update(file, request.automatic),
        None => Err("Could not find the user settings folder.".into()),
    };
    saved.map_err(|error| crate::api_error(StatusCode::INTERNAL_SERVER_ERROR, error))?;
    let waiting = updater.state().phase == Phase::Available;
    if request.automatic && waiting {
        let updater = updater.clone();
        tokio::spawn(async move { updater.check(false).await });
    }
    Ok(Json(updater.status()))
}

async fn restart(Extension(updater): Extension<Updater>) -> StatusAnswer {
    let refuse = |updater: &Updater| (StatusCode::CONFLICT, Json(updater.status()));
    if updater.state().installed.is_none() {
        return refuse(&updater);
    }
    // Keep hold of this: nothing may touch the program from here on.
    let Ok(busy) = updater.0.busy.clone().try_lock_owned() else {
        return refuse(&updater);
    };
    let program = updater.0.installation.clone().map(|place| place.program);
    let ready = tokio::task::spawn_blocking(move || {
        program.is_some_and(|program| version_of(&program, RUN_TIMEOUT).is_ok())
    })
    .await
    .unwrap_or(false);
    if !ready {
        updater.state().message = Some(
            "The new version could not be started, so the companion kept running. \
             Download it again from the release page."
                .into(),
        );
        return refuse(&updater);
    }
    std::mem::forget(busy);
    updater.0.restart.notify_one();
    (StatusCode::OK, Json(updater.status()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: Version = Version(1, 10, 0);

    /// A new folder that is deleted again at the end of the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let path = env::temp_dir().join(format!("companion-update-{name}-{id}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }

        fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, content).unwrap();
            path
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tar_of(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut archive = tar::Builder::new(gzip);
        for (path, kind, content) in entries {
            let mut header = tar::Header::new_ustar();
            // Set directly, as the library refuses to write unsafe paths.
            header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_entry_type(*kind);
            header.set_mode(0o644);
            header.set_size(content.len() as u64);
            if *kind == tar::EntryType::Symlink {
                header.set_link_name("/etc/passwd").unwrap();
            }
            header.set_cksum();
            archive.append(&header, *content).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (path, content) in entries {
            let options = zip::write::SimpleFileOptions::default();
            archive.start_file(*path, options).unwrap();
            archive.write_all(content).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    #[test]
    fn versions_compare_as_numbers() {
        let parse = |text| Version::parse(text).unwrap();
        assert!(parse("v0.10.0") > parse("0.9.9"));
        assert!(parse("1.0.0") > parse("0.99.99"));
        assert!(parse("0.5.10") > parse("0.5.9"));
        assert_eq!(parse("v0.5.0"), parse("0.5.0"));
        for odd in [
            "",
            "v",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.3-rc1",
            "1.2.x",
            "1..3",
            "+1.2.3",
            "vv1.2.3",
            " 1.2.3",
            "1.2.99999999999",
        ] {
            assert_eq!(Version::parse(odd), None, "{odd:?}");
        }
        assert!(Version::parse(RUNNING).is_some());
        assert_eq!(version_line(), format!("Star Map Companion {RUNNING}"));
    }

    #[test]
    fn only_https_addresses_on_github_are_used() {
        let ok = |url: &str| from_github(&url.parse().unwrap());
        assert!(ok("https://api.github.com/repos/a/b/releases/latest"));
        assert!(ok("https://github.com/a/b"));
        assert!(ok("https://release-assets.githubusercontent.com/x?y=z"));
        for bad in [
            "http://github.com/a/b",
            "https://github.com:8443/a",
            "https://github.com@evil.example/a",
            "https://github.com.evil.example/a",
            "https://evilgithubusercontent.com/a",
            "https://gist.github.com/a",
            "https://127.0.0.1/a",
            "http://localhost/a",
            "/relative",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }

    fn answer(change: impl FnOnce(&mut serde_json::Value)) -> Result<Option<Release>, Failure> {
        let name = package_name(NEW).unwrap();
        let mut answer = serde_json::json!({
            "tag_name": format!("v{NEW}"),
            "assets": [{
                "name": format!("{name}.{PACKAGE_EXTENSION}"),
                "size": 5,
                "digest": format!("sha256:{}", "aB".repeat(32)),
                "browser_download_url": "https://github.com/a/b/releases/download/x/y",
            }],
        });
        change(&mut answer);
        Release::read(answer.to_string().as_bytes())
    }

    #[test]
    fn releases_without_a_trustworthy_download_are_not_installable() {
        let release = answer(|_| {}).unwrap().unwrap();
        assert_eq!(release.version, NEW);
        assert_eq!(release.package.unwrap().sha256, "ab".repeat(32));

        for field in ["draft", "prerelease"] {
            assert!(answer(|a| a[field] = true.into()).unwrap().is_none());
        }
        assert!(
            answer(|a| a["tag_name"] = "nightly".into())
                .unwrap()
                .is_none()
        );
        assert!(Release::read(b"<html>").is_err());

        type Change = fn(&mut serde_json::Value);
        let changes: [Change; 7] = [
            |a| a["assets"] = serde_json::json!([]),
            |a| a["assets"][0]["name"] = "star-map-companion-1.10.0-other.tar.gz".into(),
            |a| a["assets"][0]["digest"] = serde_json::Value::Null,
            |a| a["assets"][0]["digest"] = "md5:abcd".into(),
            |a| a["assets"][0]["digest"] = "sha256:abcd".into(),
            |a| a["assets"][0]["size"] = (PACKAGE_LIMIT + 1).into(),
            |a| a["assets"][0]["browser_download_url"] = "https://evil.example/x".into(),
        ];
        for (index, change) in changes.into_iter().enumerate() {
            let release = answer(change).unwrap().unwrap();
            assert!(release.package.is_err(), "change {index}");
        }
    }

    /// Unpack into a file and return what was written.
    fn unpacked(
        folder: &Folder,
        unpack: impl FnOnce(&mut File) -> Result<(), Failure>,
    ) -> Result<Vec<u8>, Failure> {
        let path = folder.0.join("out");
        unpack(&mut File::create(&path).unwrap())?;
        Ok(fs::read(path).unwrap())
    }

    #[test]
    fn only_the_program_is_taken_from_a_tarball() {
        use tar::EntryType::{Directory, Regular, Symlink};
        let folder = Folder::new("tar");
        let package = tar_of(&[
            ("p/", Directory, b""),
            ("../p/app", Regular, b"above"),
            ("/p/app", Regular, b"absolute"),
            ("p/../p/app", Regular, b"roundabout"),
            ("p/app", Symlink, b""),
            ("p/app", Regular, b"program"),
        ]);
        let unpack = |package: &[u8]| unpacked(&folder, |to| unpack_tar(package, "p/app", to));
        assert_eq!(unpack(&package).unwrap(), b"program");
        assert_eq!(folder.names(), ["out"]);

        assert!(unpack(&package[..package.len() / 2]).is_err());
        assert!(unpack(b"not an archive").is_err());
        assert!(unpack(&tar_of(&[("p/app", Regular, b"")])).is_err());
        assert!(unpack(&tar_of(&[("p/app", Symlink, b"")])).is_err());
        assert!(unpack(&tar_of(&[("../p/app", Regular, b"above")])).is_err());
    }

    #[test]
    fn only_the_program_is_taken_from_a_zip() {
        let folder = Folder::new("zip");
        let package = zip_of(&[
            ("../p/app.exe", b"above"),
            ("C:\\p\\app.exe", b"absolute"),
            ("p/other.exe", b"other"),
            ("p\\app.exe", b"program"),
        ]);
        let unpack = |package: &[u8]| {
            unpacked(&folder, |to| {
                unpack_zip(io::Cursor::new(package), "p/app.exe", to)
            })
        };
        assert_eq!(unpack(&package).unwrap(), b"program");
        assert_eq!(
            unpack(&zip_of(&[("p/app.exe", b"slash")])).unwrap(),
            b"slash"
        );
        assert_eq!(folder.names(), ["out"]);

        assert!(unpack(&package[..package.len() / 2]).is_err());
        assert!(unpack(&zip_of(&[("../p/app.exe", b"above")])).is_err());
        assert!(unpack(&zip_of(&[("p/app.exe", b"")])).is_err());
    }

    type Swap = fn(&Installation, &Path, bool) -> io::Result<()>;

    fn swaps() -> Vec<Swap> {
        vec![Installation::swap, Installation::swap_by_moving]
    }

    #[test]
    fn a_swap_keeps_the_right_version_to_go_back_to() {
        for swap in swaps() {
            let folder = Folder::new("swap");
            let place = Installation::at(folder.write(PROGRAM, "one")).unwrap();
            let read = |path: PathBuf| fs::read_to_string(path).unwrap();
            for (new, keep, previous) in [
                ("two", false, "one"),
                ("three", true, "one"),
                ("four", false, "three"),
            ] {
                swap(&place, &folder.write("new", new), keep).unwrap();
                assert_eq!(read(place.program.clone()), new);
                assert_eq!(read(place.previous()), previous);
            }
            assert_eq!(folder.names().len(), 2, "{:?}", folder.names());
        }
    }

    #[test]
    fn a_failed_swap_leaves_the_program_as_it_was() {
        for swap in swaps() {
            let folder = Folder::new("rollback");
            let place = Installation::at(folder.write(PROGRAM, "one")).unwrap();
            fs::write(place.previous(), "zero").unwrap();
            for keep in [false, true] {
                swap(&place, &folder.0.join("missing"), keep).unwrap_err();
                assert_eq!(fs::read_to_string(&place.program).unwrap(), "one");
                assert!(place.previous().exists());
            }
            assert_eq!(folder.names().len(), 2, "{:?}", folder.names());
        }
    }

    /// Not a test: the program that the next test replaces while it runs.
    #[test]
    #[ignore = "only runs as a child of another test"]
    fn stays_running() {
        println!("running");
        std::thread::sleep(Duration::from_secs(60));
    }

    /// Windows treats running programs specially, so this uses real ones.
    #[test]
    fn running_programs_can_be_replaced() {
        let folder = Folder::new("running");
        let this = env::current_exe().unwrap();
        let program = folder.0.join(PROGRAM);
        fs::copy(&this, &program).unwrap();
        let place = Installation::at(program.clone()).unwrap();
        let run = || {
            let mut child = Command::new(&program)
                .args([
                    "--exact",
                    "update::tests::stays_running",
                    "--ignored",
                    "--nocapture",
                ])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            // Wait until it is really running.
            let mut output = child.stdout.take().unwrap();
            let mut seen = Vec::new();
            while !seen.ends_with(b"running\n") {
                let mut byte = [0];
                output.read_exact(&mut byte).unwrap();
                if byte != *b"\r" {
                    seen.push(byte[0]);
                }
            }
            (child, output)
        };
        let mut children = vec![run()];
        // The second time, `.previous` is a running program as well.
        for _ in 0..2 {
            let new = folder.0.join("new");
            fs::copy(&this, &new).unwrap();
            place.swap(&new, false).unwrap();
            assert!(place.previous().exists());
            children.push(run());
        }
        for (child, _) in &mut children {
            assert!(child.try_wait().unwrap().is_none(), "the old copy stopped");
            child.kill().unwrap();
            child.wait().unwrap();
        }
        // What could not be deleted while it ran is cleaned up later.
        let _lock = FolderLock::take(&place).unwrap();
        place.clean();
        drop(_lock);
        assert_eq!(folder.names().len(), 2, "{:?}", folder.names());
    }

    #[test]
    fn one_folder_is_updated_by_one_companion_at_a_time() {
        let folder = Folder::new("lock");
        let place = Installation::at(folder.write(PROGRAM, "one")).unwrap();
        let lock = FolderLock::take(&place).unwrap();
        assert!(FolderLock::take(&place).is_err());
        place.clean();
        assert!(FolderLock::take(&place).is_err());
        drop(lock);
        assert_eq!(folder.names(), [PROGRAM]);
        drop(FolderLock::take(&place).unwrap());
    }

    #[test]
    fn copies_that_should_not_update_themselves_say_why() {
        let folder = Folder::new("blocked");
        let place = Installation::at(folder.write(PROGRAM, "one")).unwrap();
        assert_eq!(place.problem(), None);
        assert_eq!(folder.names(), [PROGRAM]);
        let mut kept = place.clone();
        kept.stem = Installation::at(place.previous()).unwrap().stem;
        assert!(kept.problem().unwrap().contains("before an update"));
        folder.write(".cargo-lock", "");
        assert!(place.problem().unwrap().contains("development build"));
        assert!(blocked(None).is_some());
    }

    #[cfg(unix)]
    mod installing {
        use super::*;
        use axum::{body::Body, http::Request, response::IntoResponse};
        use std::{
            os::unix::fs::{PermissionsExt, symlink},
            sync::atomic::{AtomicUsize, Ordering},
        };
        use tokio::net::TcpListener;
        use tower::ServiceExt;

        const OLD: Version = Version(1, 0, 0);

        fn sha256(bytes: &[u8]) -> String {
            ring::digest::digest(&SHA256, bytes)
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        }

        fn script(version: Version) -> String {
            format!("#!/bin/sh\n[ \"$1\" = --version ] && echo Star Map Companion {version}\n")
        }

        fn package(version: Version, program: &str) -> Vec<u8> {
            let path = format!("{}/{PROGRAM}", package_name(version).unwrap());
            tar_of(&[(&path, tar::EntryType::Regular, program.as_bytes())])
        }

        /// How the pretend GitHub misbehaves.
        #[derive(Clone, Default)]
        struct Fault {
            digest: Option<String>,
            extra_size: i64,
            redirect: Option<String>,
            break_off: bool,
        }

        struct GitHub {
            url: String,
            downloads: Arc<AtomicUsize>,
        }

        async fn github(version: Version, package: Vec<u8>, fault: Fault) -> GitHub {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let name = package_name(version).unwrap();
            let digest = fault.digest.unwrap_or_else(|| sha256(&package));
            let release = serde_json::json!({
                "tag_name": format!("v{version}"),
                "draft": false,
                "prerelease": false,
                "assets": [{
                    "name": format!("{name}.{PACKAGE_EXTENSION}"),
                    "size": package.len() as i64 + fault.extra_size,
                    "digest": format!("sha256:{digest}"),
                    "browser_download_url": format!("{base}/download"),
                }],
            });
            let target = fault.redirect.unwrap_or(format!("{base}/file"));
            let downloads = Arc::new(AtomicUsize::new(0));
            let counter = downloads.clone();
            let app = Router::new()
                .route("/latest", get(move || async move { Json(release) }))
                .route(
                    "/download",
                    get(move || async move { (StatusCode::FOUND, [(header::LOCATION, target)]) }),
                )
                .route(
                    "/file",
                    get(move |headers: axum::http::HeaderMap| async move {
                        assert_eq!(headers[header::USER_AGENT], "star-map-companion");
                        counter.fetch_add(1, Ordering::SeqCst);
                        if fault.break_off {
                            let length = package.len();
                            let half = Bytes::from(package[..length / 2].to_vec());
                            let body = broken_off(half);
                            return ([(header::CONTENT_LENGTH, length.to_string())], body)
                                .into_response();
                        }
                        package.into_response()
                    }),
                );
            tokio::spawn(axum::serve(listener, app).into_future());
            GitHub {
                url: format!("{base}/latest"),
                downloads,
            }
        }

        /// A body that ends with an error after `first`.
        fn broken_off(first: Bytes) -> Body {
            struct Broken(Option<Bytes>);
            impl hyper::body::Body for Broken {
                type Data = Bytes;
                type Error = io::Error;
                fn poll_frame(
                    mut self: std::pin::Pin<&mut Self>,
                    _: &mut std::task::Context<'_>,
                ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, io::Error>>>
                {
                    std::task::Poll::Ready(Some(match self.0.take() {
                        Some(bytes) => Ok(hyper::body::Frame::data(bytes)),
                        None => Err(io::ErrorKind::ConnectionReset.into()),
                    }))
                }
            }
            Body::new(Broken(Some(first)))
        }

        fn install_old(folder: &Folder) -> PathBuf {
            let program = folder.write(PROGRAM, script(OLD));
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            program
        }

        fn updater(folder: &Folder, github: &GitHub, program: &Path) -> Updater {
            Updater::with(
                Some(OLD),
                github.url.parse().unwrap(),
                Some(folder.0.join("config/settings.json")),
                Some(program.to_path_buf()),
                false,
            )
        }

        async fn settled(updater: &Updater) -> Status {
            let wait = async {
                while updater.is_downloading() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            timeout(Duration::from_secs(20), wait).await.unwrap();
            updater.status()
        }

        async fn send(
            updater: &Updater,
            method: &str,
            path: &str,
            body: &str,
        ) -> (StatusCode, serde_json::Value) {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap();
            let response = updater.routes::<()>().oneshot(request).await.unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&body).unwrap())
        }

        #[tokio::test]
        async fn a_new_release_replaces_the_program_behind_a_link() {
            let folder = Folder::new("install");
            let links = Folder::new("install-links");
            let program = install_old(&folder);
            let link = links.0.join(PROGRAM);
            symlink(&program, &link).unwrap();
            let github = github(NEW, package(NEW, &script(NEW)), Fault::default()).await;
            // As `new` does with the path of the running program.
            let updater = updater(&folder, &github, &link.canonicalize().unwrap());

            let (code, before) = send(&updater, "GET", "/api/update", "").await;
            assert_eq!(code, StatusCode::OK);
            assert_eq!(
                before,
                serde_json::json!({
                    "version": RUNNING, "state": "current", "latest": null, "url": null,
                    "message": null, "automatic": true, "can_install": true,
                })
            );
            assert_eq!(
                send(&updater, "POST", "/api/update/restart", "").await.0,
                StatusCode::CONFLICT
            );

            assert_eq!(
                send(&updater, "POST", "/api/update/check", "").await.0,
                StatusCode::OK
            );
            let status = settled(&updater).await;
            assert_eq!(status.state, Phase::Installed, "{:?}", status.message);
            assert_eq!(status.latest.unwrap(), "1.10.0");
            assert!(status.url.unwrap().ends_with("/releases/tag/v1.10.0"));

            assert!(link.is_symlink());
            assert_eq!(version_of(&link, RUN_TIMEOUT), Ok(NEW));
            let place = Installation::at(program).unwrap();
            assert_eq!(version_of(&place.previous(), RUN_TIMEOUT), Ok(OLD));
            assert_eq!(folder.names(), [PROGRAM, "star-map-companion.previous"]);

            assert_eq!(
                send(&updater, "POST", "/api/update/restart", "").await.0,
                StatusCode::OK
            );
            timeout(Duration::from_secs(1), updater.restart_requested())
                .await
                .unwrap();
        }

        #[tokio::test]
        async fn nothing_is_replaced_by_a_bad_download() {
            let good = || package(NEW, &script(NEW));
            let cases = [
                (
                    "checksum",
                    good(),
                    Fault {
                        digest: Some("0".repeat(64)),
                        ..Fault::default()
                    },
                ),
                (
                    "larger",
                    good(),
                    Fault {
                        extra_size: -1,
                        ..Fault::default()
                    },
                ),
                (
                    "other address",
                    good(),
                    Fault {
                        redirect: Some("http://localhost:1/x".into()),
                        ..Fault::default()
                    },
                ),
                (
                    "version",
                    package(NEW, &script(Version(1, 9, 0))),
                    Fault::default(),
                ),
                (
                    "impostor",
                    package(NEW, "#!/bin/sh\necho hello\n"),
                    Fault::default(),
                ),
                (
                    "crash",
                    package(NEW, "#!/bin/sh\nexit 3\n"),
                    Fault::default(),
                ),
                (
                    "not a program",
                    package(NEW, "\u{0}\u{1}"),
                    Fault::default(),
                ),
                ("no program", tar_of(&[]), Fault::default()),
                ("other folder", package(OLD, &script(NEW)), Fault::default()),
            ];
            for (what, package, fault) in cases {
                let folder = Folder::new("bad");
                let program = install_old(&folder);
                let github = github(NEW, package, fault).await;
                let updater = updater(&folder, &github, &program);
                updater.check(false).await;
                let status = settled(&updater).await;
                assert_eq!(status.state, Phase::Failed, "{what}");
                assert!(status.message.is_some(), "{what}");
                assert_eq!(version_of(&program, RUN_TIMEOUT), Ok(OLD), "{what}");
                assert_eq!(folder.names(), [PROGRAM], "{what}");

                // It isn't fetched again until the player asks for it.
                let downloads = github.downloads.load(Ordering::SeqCst);
                updater.check(false).await;
                assert_eq!(settled(&updater).await.state, Phase::Available, "{what}");
                assert_eq!(github.downloads.load(Ordering::SeqCst), downloads, "{what}");
            }
        }

        #[tokio::test]
        async fn an_interrupted_download_is_quiet_unless_the_player_asked() {
            for fault in [
                Fault {
                    break_off: true,
                    ..Fault::default()
                },
                Fault {
                    extra_size: 1,
                    ..Fault::default()
                },
            ] {
                let folder = Folder::new("interrupted");
                let program = install_old(&folder);
                let github = github(NEW, package(NEW, &script(NEW)), fault).await;
                let updater = updater(&folder, &github, &program);
                updater.check(false).await;
                let status = settled(&updater).await;
                assert_eq!(status.state, Phase::Available);
                assert_eq!(status.message, None);

                let (_, answer) = send(&updater, "POST", "/api/update/install", "").await;
                assert_eq!(answer["state"], "downloading");
                let status = settled(&updater).await;
                assert_eq!(status.state, Phase::Failed);
                assert!(status.message.unwrap().contains("Could not reach GitHub"));
                assert_eq!(github.downloads.load(Ordering::SeqCst), 2);
                assert_eq!(folder.names(), [PROGRAM]);
            }
        }

        #[tokio::test]
        async fn being_offline_is_only_mentioned_when_asked() {
            let folder = Folder::new("offline");
            let program = install_old(&folder);
            let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/latest", closed.local_addr().unwrap());
            drop(closed);
            let github = GitHub {
                url,
                downloads: Arc::default(),
            };
            let updater = updater(&folder, &github, &program);
            assert_eq!(updater.check(false).await, RETRY_AFTER);
            let status = updater.status();
            assert_eq!((status.state, status.message), (Phase::Current, None));
            let (_, answer) = send(&updater, "POST", "/api/update/check", "").await;
            assert_eq!(answer["state"], "failed");
        }

        #[tokio::test]
        async fn automatic_updates_can_be_turned_off() {
            let folder = Folder::new("manual");
            let program = install_old(&folder);
            let github = github(NEW, package(NEW, &script(NEW)), Fault::default()).await;
            let updater = updater(&folder, &github, &program);
            let (code, answer) =
                send(&updater, "PUT", "/api/update", r#"{"automatic": false}"#).await;
            assert_eq!(
                (code, &answer["automatic"]),
                (StatusCode::OK, &false.into())
            );
            updater.check(false).await;
            let status = settled(&updater).await;
            assert_eq!(status.state, Phase::Available);
            assert!(status.can_install && !status.automatic);
            assert_eq!(github.downloads.load(Ordering::SeqCst), 0);

            send(&updater, "POST", "/api/update/install", "").await;
            assert_eq!(settled(&updater).await.state, Phase::Installed);
        }

        #[tokio::test]
        async fn older_and_equal_releases_are_ignored() {
            for version in [OLD, Version(0, 99, 0)] {
                let folder = Folder::new("older");
                let program = install_old(&folder);
                let github = github(
                    version,
                    package(version, &script(version)),
                    Fault::default(),
                )
                .await;
                let updater = updater(&folder, &github, &program);
                updater.check(true).await;
                assert_eq!(updater.status().state, Phase::Current);
                send(&updater, "POST", "/api/update/install", "").await;
                assert_eq!(settled(&updater).await.state, Phase::Current);
                assert_eq!(github.downloads.load(Ordering::SeqCst), 0);
            }
        }

        #[tokio::test]
        async fn copies_on_other_ports_share_one_update() {
            let folder = Folder::new("shared");
            let program = install_old(&folder);
            let first = github(NEW, package(NEW, &script(NEW)), Fault::default()).await;
            let updaters: Vec<_> = (0..4).map(|_| updater(&folder, &first, &program)).collect();
            for updater in &updaters {
                updater.check(false).await;
            }
            for updater in &updaters {
                assert_eq!(settled(updater).await.state, Phase::Installed);
            }
            assert_eq!(first.downloads.load(Ordering::SeqCst), 1);
            let place = Installation::at(program.clone()).unwrap();
            assert_eq!(version_of(&place.previous(), RUN_TIMEOUT), Ok(OLD));

            // A second release before the restart still goes back to the
            // version that is running, not to one that was never used.
            let newer = Version(1, 11, 0);
            let second = github(newer, package(newer, &script(newer)), Fault::default()).await;
            let updater = updater(&folder, &second, &program);
            updater.check(false).await;
            assert_eq!(settled(&updater).await.state, Phase::Installed);
            assert_eq!(version_of(&program, RUN_TIMEOUT), Ok(newer));
            assert_eq!(version_of(&place.previous(), RUN_TIMEOUT), Ok(OLD));
            assert_eq!(folder.names(), [PROGRAM, "star-map-companion.previous"]);
        }

        #[tokio::test]
        async fn a_later_failure_does_not_hide_an_installed_version() {
            let folder = Folder::new("later");
            let program = install_old(&folder);
            let github = github(NEW, tar_of(&[]), Fault::default()).await;
            let updater = updater(&folder, &github, &program);
            updater.state().installed = Some(Version(1, 5, 0));
            updater.check(false).await;
            let status = settled(&updater).await;
            assert_eq!(status.state, Phase::Installed);
            assert_eq!(status.latest.unwrap(), "1.5.0");
            assert!(status.message.is_some());
        }

        #[tokio::test]
        async fn a_read_only_folder_only_reports_the_release() {
            let folder = Folder::new("read-only");
            let program = install_old(&folder);
            let github = github(NEW, package(NEW, &script(NEW)), Fault::default()).await;
            let mode =
                |mode| fs::set_permissions(&folder.0, fs::Permissions::from_mode(mode)).unwrap();
            mode(0o555);
            if File::create(folder.0.join("root")).is_ok() {
                return mode(0o755); // Permissions don't stop root.
            }
            let updater = Updater::with(
                Some(OLD),
                github.url.parse().unwrap(),
                None,
                Some(program.clone()),
                false,
            );
            updater.check(false).await;
            let status = settled(&updater).await;
            send(&updater, "POST", "/api/update/install", "").await;
            settled(&updater).await;
            mode(0o755);
            assert_eq!(status.state, Phase::Available);
            assert!(!status.can_install);
            assert!(status.message.unwrap().contains("release page"));
            assert_eq!(github.downloads.load(Ordering::SeqCst), 0);
            assert_eq!(folder.names(), [PROGRAM]);
        }

        #[tokio::test]
        async fn turning_updates_off_turns_everything_off() {
            let folder = Folder::new("off");
            let program = install_old(&folder);
            let github = github(NEW, package(NEW, &script(NEW)), Fault::default()).await;
            let url = github.url.parse().unwrap();
            let updater = Updater::with(Some(OLD), url, None, Some(program), true);
            updater.start();
            for path in ["check", "install", "restart"] {
                let (_, answer) = send(&updater, "POST", &format!("/api/update/{path}"), "").await;
                assert_eq!(answer["state"], "off");
                assert_eq!(answer["can_install"], false);
                assert_eq!(answer["latest"], serde_json::Value::Null);
            }
        }

        #[test]
        fn a_program_that_hangs_is_stopped() {
            let folder = Folder::new("hangs");
            let program = folder.write("hangs", "#!/bin/sh\nexec sleep 60\n");
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            let started = Instant::now();
            assert!(version_of(&program, Duration::from_millis(300)).is_err());
            assert!(started.elapsed() < Duration::from_secs(10));
        }
    }
}
