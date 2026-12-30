//! Runs the real program, the way Docker does.

#[path = "common/discord.rs"]
mod discord;
#[path = "common/folder.rs"]
mod folder;
#[cfg(feature = "test-discord")]
#[path = "common/github.rs"]
mod github;
#[cfg(feature = "test-discord")]
use discord as fake_discord;

use std::{
    io::{BufRead, BufReader, Read},
    net::{SocketAddr, TcpListener},
    process::{Child, Command, Output, Stdio},
    sync::{
        atomic::{AtomicU16, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use discord::{CLIENT_ID, CLIENT_SECRET};
use folder::Folder;

const PUBLIC_URL: &str = "https://starmap.example.org";
const PATIENCE: Duration = Duration::from_secs(20);

fn command(folder: &Folder, address: SocketAddr, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_star-map-server"));
    command
        .args(arguments)
        .env_clear()
        .env("PUBLIC_URL", PUBLIC_URL)
        .env("DISCORD_CLIENT_ID", CLIENT_ID)
        .env("DISCORD_CLIENT_SECRET", CLIENT_SECRET)
        .env("DATA_DIR", &folder.0)
        .env("LISTEN", address.to_string())
        .stdin(Stdio::null());
    command
}

fn text(output: &Output) -> String {
    let text = [&output.stdout[..], &output.stderr[..]].concat();
    String::from_utf8(text).unwrap()
}

/// A running server, stopped when the test ends.
struct Server {
    process: Child,
    lines: Receiver<String>,
}

impl Server {
    fn start(command: &mut Command) -> Self {
        let mut process = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (sender, lines) = channel();
        let outputs: [Box<dyn Read + Send>; 2] = [
            Box::new(process.stdout.take().unwrap()),
            Box::new(process.stderr.take().unwrap()),
        ];
        for output in outputs {
            let sender = sender.clone();
            thread::spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    let _ = sender.send(line);
                }
            });
        }
        Self { process, lines }
    }

    /// Read the log up to a line that starts like this.
    fn wait_for(&self, start: &str) -> String {
        loop {
            let line = self.lines.recv_timeout(PATIENCE).expect(start);
            if line.starts_with(start) {
                return line;
            }
        }
    }

    /// Stop as Docker does. Returns the rest of the log.
    fn stop(self) -> String {
        self.stop_within(Duration::from_secs(6))
    }

    fn stop_within(mut self, time: Duration) -> String {
        let started = Instant::now();
        let id = self.process.id().to_string();
        assert!(Command::new("kill").arg(id).status().unwrap().success());
        let status = self.process.wait().unwrap();
        assert!(status.success(), "{status}");
        assert!(started.elapsed() < time);
        self.lines.iter().collect::<Vec<_>>().join("\n")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// A free port. Each test gets another one, because nothing holds it until the
/// server starts.
fn free_address() -> SocketAddr {
    static NEXT: AtomicU16 = AtomicU16::new(5140);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!(port < 5150, "no free port");
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
            return listener.local_addr().unwrap();
        }
    }
}

async fn ask(address: SocketAddr, request: String) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

/// Send something as a script on the server's own page does.
async fn post(address: SocketAddr, path: &str, body: &str) -> String {
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: a\r\nx-star-map-api: 1\r\nOrigin: {PUBLIC_URL}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    ask(address, request).await
}

async fn get(address: SocketAddr, path: &str, headers: &str) -> String {
    let request = format!("GET {path} HTTP/1.1\r\nHost: a\r\n{headers}\r\n");
    ask(address, request).await
}

fn header<'a>(answer: &'a str, name: &str) -> &'a str {
    let line = answer.lines().find(|line| line.starts_with(name));
    line.unwrap_or_else(|| panic!("no {name}: {answer}"))[name.len()..].trim_start_matches(": ")
}

#[tokio::test]
async fn a_missing_setting_is_one_clear_sentence() {
    let folder = Folder::new();
    let address = free_address();
    for name in ["PUBLIC_URL", "DISCORD_CLIENT_ID", "DISCORD_CLIENT_SECRET"] {
        let mut command = command(&folder, address, &[]);
        let output = command.env_remove(name).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        let told = text(&output);
        assert!(told.starts_with(&format!("{name} is missing.")), "{told}");
        assert_eq!(told.lines().count(), 1);
    }
    let mut command = command(&folder, address, &[]);
    let output = command.env("DATA_DIR", "/nowhere").output().unwrap();
    assert!(text(&output).starts_with("The data folder /nowhere can't be used"));
}

#[tokio::test]
async fn settings_for_feedback_are_checked_without_showing_the_token() {
    let folder = Folder::new();
    let address = free_address();
    let (repository, token) = ("octocat/feedback", "github_pat_secret");
    for (repository, token, told) in [
        (repository, "", "FEEDBACK_TOKEN is missing."),
        ("", token, "FEEDBACK_REPOSITORY is missing."),
        ("feedback", token, "FEEDBACK_REPOSITORY must be"),
    ] {
        let mut command = command(&folder, address, &[]);
        command.env("FEEDBACK_REPOSITORY", repository);
        let output = command.env("FEEDBACK_TOKEN", token).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        let said = text(&output);
        assert!(said.starts_with(told), "{said}");
        assert!(said.lines().count() == 1 && !said.contains("secret"));
    }
}

/// Whoever could set these would get the server's secrets.
#[cfg(not(feature = "test-discord"))]
#[test]
fn a_normal_build_knows_no_stand_ins() {
    let program = std::fs::read(env!("CARGO_BIN_EXE_star-map-server")).unwrap();
    for name in ["TEST_DISCORD_URL", "TEST_GITHUB_URL"] {
        let is_there = |bytes: &[u8]| bytes == name.as_bytes();
        assert!(!program.windows(name.len()).any(is_there), "{name}");
    }
    let real = b"https://api.github.com";
    assert!(program.windows(real.len()).any(|bytes| bytes == real));
}

/// Give the first account a session of an app, as if somebody had signed in.
#[cfg(feature = "test-discord")]
fn add_owner(folder: &Folder, token: &str) {
    use ring::digest::{SHA256, digest};

    let database = rusqlite::Connection::open(folder.0.join("community.db")).unwrap();
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
    let add = "INSERT INTO accounts (id, discord_id, name, role, joined_at, last_seen_at,
                   seen_before, rank)
               VALUES ('ada', '90001', 'Ada', 'owner', ?1, ?1, ?1, 'member')";
    database.execute(add, [now]).unwrap();
    let hash = digest(&SHA256, token.as_bytes());
    let add = "INSERT INTO sessions (token_hash, account, device, last_used_at)
               VALUES (?1, 'ada', 'PC', ?2)";
    let added = database.execute(add, rusqlite::params![hash.as_ref(), now]);
    added.unwrap();
}

#[cfg(feature = "test-discord")]
#[tokio::test(flavor = "multi_thread")]
async fn a_report_survives_a_stop_in_the_middle() {
    use github::{Act, Fail, FakeGitHub, REPOSITORY, TOKEN};

    let github = FakeGitHub::start().await;
    let folder = Folder::new();
    let address = free_address();
    let made = command(&folder, address, &["owner-invite"]).output();
    assert!(made.unwrap().status.success());
    let token = "t".repeat(43);
    add_owner(&folder, &token);
    let start = || {
        let mut command = command(&folder, address, &[]);
        command
            .env("FEEDBACK_REPOSITORY", REPOSITORY)
            .env("FEEDBACK_TOKEN", TOKEN)
            .env("TEST_GITHUB_URL", &github.url);
        Server::start(&mut command)
    };
    let mut logs = String::new();

    // A GitHub that doesn't answer keeps nobody from using the server.
    github.fail(Act::Look, Fail::Hang, usize::MAX);
    let server = start();
    server.wait_for("Star Map community server");
    while !github.has_seen(Act::Look) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let status = get(address, "/v1/status", "").await;
    assert!(status.contains(r#""feedback":false"#), "{status}");
    logs += &server.stop();

    github.recover();
    github.set("private", false.into());
    let server = start();
    logs += &server.wait_for("Others can read the repository octocat/feedback");
    logs += &server.stop();

    github.set("private", true.into());
    let body = r#"{"report":{"format":1,"id":"the-id-of-a-report","kind":"idea",
        "what":"A purple button","app":{"version":"1","system":"linux","device":"phone"}}}"#;
    let request = format!(
        "POST /v1/feedback HTTP/1.1\r\nHost: a\r\nx-star-map-api: 1\r\n\
         Authorization: Bearer {token}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    github.fail(Act::OpenIssue, Fail::Hang, usize::MAX);
    let server = start();
    server.wait_for("Feedback reports go to the private repository octocat/feedback.");
    assert!(
        get(address, "/v1/status", "")
            .await
            .contains(r#""feedback":true"#)
    );
    let sending = tokio::spawn(ask(address, request.clone()));
    while !github.has_seen(Act::OpenIssue) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Docker waits for ten seconds.
    logs += &server.stop_within(Duration::from_secs(10));
    sending.abort();
    assert_eq!((github.files().len(), github.issues().len()), (1, 0));

    github.recover();
    let server = start();
    server.wait_for("Feedback reports go to");
    let deadline = Instant::now() + 2 * PATIENCE;
    loop {
        // At first the issue may still be on its way, as far as the server knows.
        let answer = ask(address, request.clone()).await;
        if answer.starts_with("HTTP/1.1 201") {
            assert!(answer.ends_with(r#"{"id":"the-id-of-a-report"}"#));
            break;
        }
        assert!(answer.contains("feedback_unavailable"), "{answer}");
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    assert!(ask(address, request).await.starts_with("HTTP/1.1 200"));
    assert_eq!((github.files().len(), github.issues().len()), (1, 1));
    logs += &server.stop();
    for secret in [TOKEN, &token, "purple", "the-id-of", "Ada", "github_pat"] {
        assert!(!logs.contains(secret), "{logs}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_starts_answers_and_stops() {
    let folder = Folder::new();
    let address = free_address();
    let run = |arguments: &[&str]| command(&folder, address, arguments).output().unwrap();
    assert!(!run(&["healthcheck"]).status.success());

    let mut only_discord = command(&folder, address, &[]);
    let server = Server::start(only_discord.env("PASSWORD_SIGN_IN", "off"));
    let link = server.wait_for(PUBLIC_URL);
    assert!(run(&["healthcheck"]).status.success());
    assert!(get(address, "/v1/status", "").await.contains("\"min\":1"));

    // A normal build only ever sends players to Discord itself.
    if !cfg!(feature = "test-discord") {
        let secret = "a".repeat(43);
        let path = format!("/v1/sign-in?port=4173&state={secret}&challenge={secret}");
        let answer = get(address, &path, "").await;
        let location = header(&answer, "location");
        assert!(location.starts_with("https://discord.com/oauth2/authorize?"));
        assert!(location.contains("redirect_uri=https%3A%2F%2Fstarmap.example.org%2Fv1%2Fdiscord"));
    }

    for arguments in [&[][..], &["restore", "community-x.db"]] {
        let refused = text(&run(arguments));
        assert!(refused.starts_with("Another server is using"), "{refused}");
    }
    // Making an owner's invite works while the server runs, and ends the first.
    let made = run(&["owner-invite"]);
    assert!(made.status.success());
    assert!(!text(&made).contains(&link) && text(&made).contains(PUBLIC_URL));

    assert_eq!(text(&run(&["owners"])), "There is no owner yet.\n");
    let refused = run(&["end-owner", "nobody"]);
    assert!(!refused.status.success());
    assert_eq!(text(&refused), "There is no owner with this ID.\n");

    let rest = server.stop();
    assert!(rest.ends_with("The server has stopped."), "{rest}");
    assert!(!rest.contains(CLIENT_SECRET) && !rest.contains("127.0.0.1"));
    assert!(!run(&["healthcheck"]).status.success());

    let again = Server::start(&mut command(&folder, address, &[]));
    assert_ne!(again.wait_for(PUBLIC_URL), link);
    again.stop();

    assert_eq!(text(&run(&["restore"])), "There are no backups yet.\n");
    assert!(text(&run(&["restore", "nothing"])).starts_with("There is no backup"));
    assert!(text(&run(&["help"])).starts_with("Usage:"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forgotten_password_is_set_anew_and_nothing_of_it_is_logged() {
    let folder = Folder::new();
    let address = free_address();
    let run = |arguments: &[&str]| command(&folder, address, arguments).output().unwrap();
    let server = Server::start(&mut command(&folder, address, &[]));
    let link = server.wait_for(PUBLIC_URL);

    let secret = "a".repeat(43);
    let path = format!("/v1/sign-in?port=4173&state={secret}&challenge={secret}");
    let page = get(address, &path, "").await;
    assert!(page.starts_with("HTTP/1.1 200") && !page.contains(&secret));

    let (first, second) = ("the very first one", "quite another one");
    let body = format!(r#"{{"username":"Zaphod","password":"{first}","invite":"{link}"}}"#);
    let answer = post(address, "/v1/web/private/account", &body).await;
    assert!(answer.contains(r#"{"url":"/?joined=1"}"#), "{answer}");
    let cookie = header(&answer, "set-cookie").split(';').next().unwrap();
    let cookie = cookie.split_once('=').unwrap().1.to_owned();
    let log_in = async |name: &str, password: &str| {
        let body = format!(r#"{{"username":"{name}","password":"{password}"}}"#);
        post(address, "/v1/web/private/sign-in", &body).await
    };
    let refused = log_in("Zaphod", second).await;
    assert!(refused.contains("wrong_password"), "{refused}");
    let refused = log_in("Trillian", second).await;
    assert!(refused.contains("wrong_password"), "{refused}");

    // Whoever runs the server can help also an owner, by ID or username.
    let owners = text(&run(&["owners"]));
    let id = owners.strip_suffix("  Zaphod\n").unwrap();
    let code = |output: Output| {
        assert!(output.status.success(), "{}", text(&output));
        let text = text(&output);
        let link = text.trim().lines().last().unwrap().to_owned();
        let code = link.strip_prefix("https://starmap.example.org/reset/");
        code.unwrap().to_owned()
    };
    let replaced = code(run(&["reset-password", "zaphod"]));
    let code = code(run(&["reset-password", id]));
    let refused = run(&["reset-password", "nobody"]);
    assert!(!refused.status.success());
    let told = "There is no account with this ID or username.\n";
    assert_eq!(text(&refused), told);
    let mut off = command(&folder, address, &["reset-password", id]);
    let refused = off.env("PASSWORD_SIGN_IN", "off").output().unwrap();
    assert!(!refused.status.success() && !text(&refused).contains("/reset/"));

    get(address, &format!("/reset/{code}"), "").await;
    let reset = async |code: &str| {
        let body = format!(r#"{{"code":"{code}","password":"{second}"}}"#);
        post(address, "/v1/web/private/reset", &body).await
    };
    assert!(reset(&replaced).await.contains("reset_invalid"));
    assert!(reset(&code).await.contains(r#""username":"Zaphod""#));
    assert!(reset(&code).await.contains("reset_invalid"));
    assert!(log_in("Zaphod", first).await.contains("wrong_password"));
    assert!(log_in("Zaphod", second).await.contains(r#"{"url":"/"}"#));

    let log = server.stop().to_lowercase();
    let secrets = [first, second, &replaced, &code, &cookie, id];
    for secret in secrets.into_iter().chain(["zaphod", "trillian", "argon2"]) {
        assert!(!log.contains(&secret.to_lowercase()), "{log}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forgotten_proxy_is_named_once() {
    let folder = Folder::new();
    let address = free_address();
    let mut command = command(&folder, address, &[]);
    let server = Server::start(command.env("TRUSTED_PROXIES", "192.168.1.5"));
    server.wait_for(PUBLIC_URL);
    for _ in 0..3 {
        get(address, "/v1/status", "").await;
        get(address, "/v1/status", "X-Forwarded-For: 8.8.4.4\r\n").await;
    }
    let log = server.stop();
    let told: Vec<_> = log
        .lines()
        .filter(|line| line.contains("TRUSTED_PROXIES"))
        .collect();
    assert_eq!(told.len(), 1, "{log}");
    assert!(told[0].ends_with("add 127.0.0.1."), "{log}");
    assert!(!log.contains("8.8.4.4"), "{log}");
}

#[cfg(feature = "test-discord")]
#[tokio::test(flavor = "multi_thread")]
async fn a_player_stays_signed_in_across_a_restart() {
    use ring::digest::{SHA256, digest};
    use serde_json::{Value, json};

    let discord = discord::FakeDiscord::start().await;
    let folder = Folder::new();
    let address = free_address();
    let start = || {
        let mut command = command(&folder, address, &[]);
        command.env("TEST_DISCORD_URL", &discord.url);
        // Straight to Discord, without a page to choose on.
        Server::start(command.env("PASSWORD_SIGN_IN", "off"))
    };
    let server = start();
    let link = server.wait_for(PUBLIC_URL);

    let (state, verifier) = ("s".repeat(43), "v".repeat(43));
    let challenge = discord::base64url(digest(&SHA256, verifier.as_bytes()).as_ref());
    let path = format!("/v1/sign-in?port=4173&state={state}&challenge={challenge}");
    let answer = get(address, &path, "").await;
    let user = json!({ "id": "90001", "username": "ada", "global_name": "Ada" });
    let back = discord.agree(header(&answer, "location"), user);
    let cookie = header(&answer, "set-cookie").split(';').next().unwrap();
    let path = back.strip_prefix(PUBLIC_URL).unwrap();
    let answer = get(address, path, &format!("Cookie: {cookie}\r\n")).await;
    let location = header(&answer, "location");
    assert!(location.starts_with("http://127.0.0.1:4173/signed-in?"));
    assert_eq!(discord::fields(location)["iss"], PUBLIC_URL);
    let code = discord::fields(location)["code"].clone();

    let body = json!({ "code": code, "verifier": verifier, "invite": link, "device": "PC" });
    let body = body.to_string();
    let request = format!(
        "POST /v1/session HTTP/1.1\r\nHost: a\r\nx-star-map-api: 1\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let answer = ask(address, request).await;
    let (_, body) = answer.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    let token = body["token"].as_str().unwrap();
    let log = server.stop();
    for secret in [&code, token, "90001", "Ada", cookie, CLIENT_SECRET] {
        assert!(!log.contains(secret), "{log}");
    }

    let server = start();
    let headers = format!("x-star-map-api: 1\r\nAuthorization: Bearer {token}\r\n");
    let me = loop {
        // It no longer has an owner's link to wait for.
        if TcpStream::connect(address).await.is_ok() {
            break get(address, "/v1/me", &headers).await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(me.contains("\"role\":\"owner\""), "{me}");
    // The app stays connected, which must not hold up the stop further down.
    let mut live = TcpStream::connect(address).await.unwrap();
    let request = format!("GET /v1/live HTTP/1.1\r\nHost: a\r\n{headers}\r\n");
    live.write_all(request.as_bytes()).await.unwrap();

    // Now that there is an account, there is a backup of it.
    let run = |arguments: &[&str]| text(&command(&folder, address, arguments).output().unwrap());
    let deadline = Instant::now() + PATIENCE;
    let backup = loop {
        let backups = run(&["restore"]);
        if backups.starts_with("community-") {
            break backups.trim().to_owned();
        }
        assert!(Instant::now() < deadline, "{backups}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let id = body["account"]["id"].as_str().unwrap();
    assert_eq!(run(&["owners"]), format!("{id}  Ada\n"));
    assert_eq!(run(&["end-owner", id]), "This is the only owner.\n");
    let stopping = Instant::now();
    assert!(!server.stop().contains("/invite/"));
    assert!(stopping.elapsed() < Duration::from_secs(2));
    let mut told = String::new();
    live.read_to_string(&mut told).await.unwrap();
    assert!(told.contains(&format!("\"online\":[\"{id}\"]")), "{told}");
    assert!(told.ends_with("0\r\n\r\n"), "{told}");
    let restored = run(&["restore", &backup]);
    assert!(
        restored.starts_with(&format!("Restored {backup}.")),
        "{restored}"
    );
    let server = start();
    while TcpStream::connect(address).await.is_err() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let me = get(address, "/v1/me", &headers).await;
    assert!(me.contains("signed_out"), "{me}");
    // The owner's account is back, so nobody is offered the ownership.
    assert!(!server.stop().contains("/invite/"));
}
