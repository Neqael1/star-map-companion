//! The live connection as an app or a browser sees it: over the router, and
//! where connections matter also through the real server.

use http_body_util::BodyExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::oneshot,
    task::JoinHandle,
    time::{Instant as Clock, sleep},
};

use super::*;
use crate::{fake_discord::listen, serve};

const SECOND: Duration = Duration::from_secs(1);
const GRACE: Duration = Duration::from_secs(30);

struct Person {
    token: String,
    id: String,
}

/// An open stream.
struct Stream {
    body: Body,
}

impl Stream {
    /// The next line, or `None` when the stream is over.
    async fn line(&mut self) -> Option<Value> {
        let frame = self.body.frame().await?.unwrap();
        let line = frame.into_data().unwrap();
        assert_eq!(line.last(), Some(&b'\n'));
        Some(serde_json::from_slice(&line).unwrap())
    }

    /// The next state. There may be pings before it.
    async fn state(&mut self) -> Value {
        loop {
            let line = self.line().await.expect("the stream ended");
            if line["type"] == "state" {
                return line;
            }
            assert_eq!(line, json!({ "type": "ping" }));
        }
    }

    async fn online(&mut self) -> Vec<String> {
        ids(&self.state().await["online"])
    }

    /// Check that nothing but pings comes for a while.
    async fn is_quiet(&mut self, time: Duration) {
        let end = Clock::now() + time;
        while let Ok(line) = tokio::time::timeout_at(end, self.line()).await {
            assert_eq!(line, Some(json!({ "type": "ping" })));
        }
    }

    /// Check that it is over, and how soon.
    async fn ends_within(&mut self, time: Duration) {
        let ending = async { while self.line().await.is_some() {} };
        timeout(time, ending).await.expect("still open");
    }
}

/// Somebody whose app is connected and reads along, until this is dropped.
struct Connected(JoinHandle<()>);

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn ids(list: &Value) -> Vec<String> {
    let ids = list.as_array().unwrap().iter();
    ids.map(|id| id.as_str().unwrap().to_owned()).collect()
}

fn sorted(people: &[&Person]) -> Vec<String> {
    let mut ids: Vec<_> = people.iter().map(|person| person.id.clone()).collect();
    ids.sort();
    ids
}

impl Community {
    /// The owner and so many members, on a clock that jumps over every wait.
    async fn people(&self, count: u32) -> Vec<Person> {
        let live = self.app.store().live().clone();
        tokio::spawn(live.keep());
        let (token, id) = self.owner().await;
        let mut people = vec![Person { token, id }];
        for number in 1..count {
            let link = self.new_link(&people[0].token, 1).await;
            let (token, id) = self.sign_in(user(number), Some(&link)).await;
            people.push(Person { token, id });
        }
        tokio::time::pause();
        people
    }

    async fn stream_with(&self, header: (&str, &str)) -> Response {
        let request = Request::get("/v1/live")
            .header("x-forwarded-for", "7.7.7.7")
            .header("x-star-map-api", "1")
            .header(header.0, header.1);
        let router = router(self.app.clone()).layer(Extension(Peer([127, 0, 0, 1].into())));
        let request = request.body(Body::empty()).unwrap();
        router.oneshot(request).await.unwrap()
    }

    async fn watch(&self, person: &Person) -> Stream {
        self.watch_with(&person.token).await
    }

    async fn connect(&self, person: &Person) -> Connected {
        let mut stream = self.watch(person).await;
        Connected(tokio::spawn(async move {
            while stream.line().await.is_some() {}
        }))
    }

    async fn watch_with(&self, token: &str) -> Stream {
        let bearer = format!("Bearer {token}");
        let answer = self.stream_with(("authorization", &bearer)).await;
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(answer.headers()["content-type"], "application/x-ndjson");
        assert_eq!(answer.headers()["x-accel-buffering"], "no");
        assert_eq!(answer.headers()["cache-control"], "no-store");
        Stream {
            body: answer.into_body(),
        }
    }

    async fn party(&self, person: &Person, method: &str, path: &str, body: Value) -> Answer {
        let body = (!body.is_null()).then_some(body);
        let path = format!("/v1/party{path}");
        self.api(method, &path, &person.token, body).await
    }

    /// Start a party and return its code.
    async fn new_party(&self, person: &Person) -> String {
        let answer = self.party(person, "POST", "", Value::Null).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        answer.json()["code"].as_str().unwrap().to_owned()
    }

    async fn join(&self, person: &Person, code: &str) -> Answer {
        let body = json!({ "code": code });
        self.party(person, "POST", "/join", body).await
    }

    async fn appear(&self, person: &Person, visible: bool) {
        let body = Some(json!({ "visible": visible }));
        let answer = self
            .api("PUT", "/v1/live/visible", &person.token, body)
            .await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    }
}

#[tokio::test]
async fn members_see_each_other_come_and_go() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let mut first = community.watch(ada).await;
    let state = first.state().await;
    let expected = json!({
        "type": "state", "online": [ada.id], "visible": true, "party": null,
    });
    assert_eq!(state, expected);

    // What changes together is told together.
    let started = Clock::now();
    let _second = community.connect(bo).await;
    let third = community.connect(cy).await;
    assert_eq!(first.online().await, sorted(&[ada, bo, cy]));
    assert!(started.elapsed() < SECOND);

    // A connection that breaks and is there again isn't told to anybody.
    drop(third);
    sleep(GRACE - SECOND).await;
    let third = community.connect(cy).await;
    first.is_quiet(GRACE * 4).await;
    drop(third);
    let started = Clock::now();
    assert_eq!(first.online().await, sorted(&[ada, bo]));
    let waited = started.elapsed();
    assert!((GRACE..GRACE + SECOND).contains(&waited), "{waited:?}");
}

#[tokio::test]
async fn a_quiet_stream_shows_that_it_is_alive() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let mut stream = community.watch(&people[0]).await;
    stream.state().await;
    for _ in 0..50 {
        let started = Clock::now();
        assert_eq!(stream.line().await.unwrap(), json!({ "type": "ping" }));
        let waited = started.elapsed().as_secs();
        assert!((24..=26).contains(&waited), "{waited}");
    }
}

#[tokio::test]
async fn a_stream_ends_at_once_with_its_session() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let mut watcher = community.watch(ada).await;
    let code = community.new_party(ada).await;
    watcher.state().await;

    let remove = format!("/v1/accounts/{}", cy.id);
    for (person, method, path, by) in [
        (bo, "DELETE", "/v1/session", bo),
        (bo, "DELETE", "/v1/sessions", bo),
        (cy, "DELETE", &remove, ada),
        (bo, "DELETE", "/v1/me", bo),
    ] {
        // The one before was signed out.
        let person = if person.id == bo.id && !path.ends_with("session") {
            tokio::time::resume();
            let (token, id) = community.sign_in(user(1), None).await;
            tokio::time::pause();
            &Person { token, id }
        } else {
            person
        };
        let by = if by.id == person.id { person } else { by };
        let mut stream = community.watch(person).await;
        assert_eq!(community.join(person, &code).await.status, StatusCode::OK);
        assert_eq!(watcher.online().await, sorted(&[ada, person]));
        let answer = community.api(method, path, &by.token, None).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{path}");
        stream.ends_within(SECOND).await;
        let started = Clock::now();
        let state = watcher.state().await;
        assert!(started.elapsed() < SECOND, "{path}");
        assert_eq!(ids(&state["online"]), sorted(&[ada]));
        assert_eq!(state["party"]["members"].as_array().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn a_session_that_runs_out_or_disappears_is_noticed_within_five_minutes() {
    let community = Community::new().await;
    let people = community.people(1).await;
    // Using the stream counts as using the session, for as long as it is open.
    let mut stream = community.watch(&people[0]).await;
    stream.state().await;
    for _ in 0..4 {
        community.skip(40 * DAY);
        stream.is_quiet(Duration::from_secs(301)).await;
    }
    // As another program with the same database would do it.
    let path = community.folder.0.join("community.db");
    let other = rusqlite::Connection::open(path).unwrap();
    other.execute("DELETE FROM sessions", []).unwrap();
    stream.ends_within(Duration::from_secs(301)).await;
    let answer = community.party(&people[0], "POST", "", Value::Null).await;
    answer.is_error(401, "signed_out");
}

#[tokio::test]
async fn who_appears_offline_is_not_given_away_by_a_sound() {
    let community = Community::new().await;
    let people = community.people(4).await;
    let [ada, bo, cy, di] = &people[..] else {
        panic!()
    };
    let mut watcher = community.watch(ada).await;
    let mut hidden = community.watch(bo).await;
    assert_eq!(watcher.state().await["online"].as_array().unwrap().len(), 1);
    assert_eq!(watcher.online().await.len(), 2);
    assert_eq!(hidden.online().await.len(), 2);
    community.appear(bo, false).await;
    assert_eq!(watcher.online().await, sorted(&[ada]));
    let own = hidden.state().await;
    assert_eq!(own["visible"], false);
    assert_eq!(ids(&own["online"]), sorted(&[ada, bo]));

    // Coming, going, a party with others who hide: not a line about any of it.
    community.appear(cy, false).await;
    let code = community.new_party(bo).await;
    let friend = community.connect(cy).await;
    let joined = community.join(cy, &code).await.json();
    assert_eq!(joined["members"][0]["online"], true);
    drop(hidden);
    watcher.is_quiet(GRACE * 2).await;
    let hidden = community.connect(bo).await;
    watcher.is_quiet(GRACE).await;
    let left = community.party(cy, "DELETE", "", Value::Null).await;
    assert_eq!(left.status, StatusCode::NO_CONTENT);
    community
        .api("DELETE", "/v1/session", &cy.token, None)
        .await;
    watcher.is_quiet(GRACE).await;
    drop(friend);

    // Nor does it change when something else is told.
    let mut waited = Vec::new();
    for hides_first in [false, true] {
        if hides_first {
            community.appear(bo, false).await;
            sleep(Duration::from_millis(100)).await;
        }
        let started = Clock::now();
        let coming = community.connect(di).await;
        assert_eq!(watcher.online().await, sorted(&[ada, di]));
        waited.push(started.elapsed());
        drop(coming);
        assert_eq!(watcher.online().await, sorted(&[ada]));
        watcher.is_quiet(SECOND).await;
    }
    let differs = waited[0].abs_diff(waited[1]);
    assert!(differs < Duration::from_millis(20), "{waited:?}");
    let _coming = community.connect(di).await;
    assert_eq!(watcher.online().await, sorted(&[ada, di]));
    drop(hidden);

    // The choice outlasts the connection.
    let mut again = community.watch(bo).await;
    assert_eq!(again.state().await["visible"], false);
    community.appear(bo, true).await;
    assert_eq!(watcher.online().await, sorted(&[ada, bo, di]));
}

#[tokio::test]
async fn a_party_is_told_to_its_members_with_names_that_can_be_told_apart() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let mut stream = community.watch(ada).await;
    let mut stranger = community.watch(cy).await;
    let code = community.new_party(ada).await;
    let party = community.join(bo, &code.to_lowercase()).await.json();
    let expected = json!({
        "code": code, "leader": ada.id, "members": [
            { "id": ada.id, "name": "player0", "online": true },
            // Without a stream.
            { "id": bo.id, "name": "player1", "online": false },
        ],
    });
    assert_eq!(party, expected);
    let mut state = stream.state().await;
    while state["party"] != expected {
        state = stream.state().await;
    }
    while stranger.online().await.len() != 2 {}
    stranger.is_quiet(SECOND).await;

    // Somebody takes the name of a member.
    tokio::time::resume();
    let twin = json!({ "id": "90002", "username": "x", "global_name": "Player1" });
    community.sign_in(twin, None).await;
    tokio::time::pause();
    let state = stream.state().await;
    let name = state["party"]["members"][1]["name"].as_str().unwrap();
    let accounts = community.api("GET", "/v1/accounts", &ada.token, None).await;
    let accounts = accounts.json()["accounts"].clone();
    let mut accounts = accounts.as_array().unwrap().iter();
    let listed = accounts.find(|it| it["id"] == *bo.id).unwrap();
    assert_eq!(listed["name"], name);
    assert!(name.starts_with("player1 ("), "{name}");

    let path = format!("/members/{}", bo.id);
    let body = json!({ "id": bo.id });
    let lead = community.party(ada, "PUT", "/leader", body).await;
    assert_eq!(lead.json()["leader"], *bo.id);
    let refused = community.party(ada, "DELETE", &path, Value::Null).await;
    refused.is_error(403, "not_allowed");
    let path = format!("/members/{}", ada.id);
    let left = community.party(bo, "DELETE", &path, Value::Null).await;
    assert_ne!(left.json()["code"], *code);
    let mut state = stream.state().await;
    while !state["party"].is_null() {
        state = stream.state().await;
    }
}

#[tokio::test]
async fn the_live_connection_and_parties_are_for_members_only() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let body = json!({ "code": "x", "id": "x", "visible": true });
    for (method, path) in [
        ("GET", "/v1/live"),
        ("PUT", "/v1/live/visible"),
        ("POST", "/v1/party"),
        ("DELETE", "/v1/party"),
        ("POST", "/v1/party/join"),
        ("DELETE", "/v1/party/members/x"),
        ("PUT", "/v1/party/leader"),
    ] {
        for token in ["", STATE] {
            let answer = community.api(method, path, token, Some(body.clone())).await;
            answer.is_error(401, "signed_out");
        }
        let answer = community.send(method, path, &[], None).await;
        answer.is_error(400, "bad_request");
    }
    for (method, path) in [("DELETE", "/members/x"), ("PUT", "/leader")] {
        let answer = community.party(ada, method, path, json!({ "id": "x" }));
        answer.await.is_error(400, "bad_request");
        community.new_party(ada).await;
        let answer = community.party(ada, method, path, json!({ "id": "x" }));
        answer.await.is_error(404, "not_found");
        // Leaving twice is fine.
        for _ in 0..2 {
            let answer = community.party(ada, "DELETE", "", Value::Null).await;
            assert_eq!(answer.status, StatusCode::NO_CONTENT);
        }
    }
    for body in [json!({}), json!([]), json!({ "code": 1 })] {
        let answer = community.party(ada, "POST", "/join", body).await;
        answer.is_error(400, "bad_request");
    }
    for _ in 0..10 {
        community
            .join(ada, "ABC234")
            .await
            .is_error(400, "bad_request");
    }
    let limited = community.join(ada, "ABC234").await;
    limited.is_error(429, "rate_limited");
    let wait: u64 = limited.header("retry-after").parse().unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
}

#[tokio::test]
async fn a_browser_only_watches() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let account = community.app.now();
    let player = Player {
        id: "90000".into(),
        name: "player0".into(),
    };
    let signing_in = move |database: &mut Database| {
        let (secret, _) = database.sign_in_on_web(&player, None, None, account)?;
        Ok(secret)
    };
    let secret = community.app.store().run(signing_in).await.unwrap();
    let cookie = format!("{WEB_COOKIE}={secret}");
    let answer = community.stream_with(("cookie", &cookie)).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut tab = Stream {
        body: answer.into_body(),
    };
    assert_eq!(tab.online().await, sorted(&[]));
    let app = community.watch(ada).await;
    assert_eq!(tab.online().await, sorted(&[ada]));
    drop(app);
    assert_eq!(tab.online().await, sorted(&[]));

    let headers = [
        ("x-star-map-api", "1"),
        ("cookie", &*cookie),
        ("origin", PUBLIC_URL),
    ];
    let answer = community.send("POST", "/v1/party", &headers, None).await;
    answer.is_error(403, "not_allowed");
    let answer = community.send("DELETE", "/v1/session", &headers, None);
    assert_eq!(answer.await.status, StatusCode::NO_CONTENT);
    tab.ends_within(SECOND).await;
}

#[tokio::test]
async fn many_players_can_share_one_address() {
    let community = Community::new().await;
    let people = community.people(1).await;
    // More streams than one client may have requests, from as many devices.
    let mut streams = Vec::new();
    for _ in 0..STREAMS_EACH {
        streams.push(community.watch(&people[0]).await);
    }
    for number in 0..AT_ONCE_CLIENT as u64 * 2 {
        let path = community.folder.0.join("community.db");
        let other = rusqlite::Connection::open(path).unwrap();
        let (id, token) = (format!("extra{number}"), format!("{number:043}"));
        let account = "INSERT INTO accounts
            (id, discord_id, name, role, joined_at, last_seen_at, rank)
            VALUES (?1, ?1, ?1, 'member', 0, 0, 'member')";
        other.execute(account, [&id]).unwrap();
        let session = "INSERT INTO sessions (token_hash, account, device, last_used_at)
             VALUES (?1, ?2, 'PC', ?3)";
        let now = community.app.now();
        let session_of = rusqlite::params![secrets::hash(&token), id, now - now % DAY];
        other.execute(session, session_of).unwrap();
        streams.push(community.watch_with(&token).await);
    }
    let answer = community.send_from("7.7.7.7", "GET", "/v1/status", &[], None);
    assert_eq!(answer.await.status, StatusCode::OK);
    let last = streams.last_mut().unwrap();
    assert_eq!(last.online().await.len(), 1 + AT_ONCE_CLIENT * 2);
}

const STREAMS_EACH: usize = 4;

// Through the server itself.

struct Running {
    address: std::net::SocketAddr,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<()>,
}

async fn run(community: &Community, connections: u32) -> Running {
    let listener = listen().await;
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let live = community.app.store().live().clone();
    let serving = serve::serve(
        listener,
        router(community.app.clone()),
        connections,
        async move {
            let _ = stopped.await;
            live.close();
        },
    );
    Running {
        address,
        stop,
        serving: tokio::spawn(serving),
    }
}

impl Running {
    async fn open(&self, person: &Person) -> TcpStream {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        let request = format!(
            "GET /v1/live HTTP/1.1\r\nHost: a\r\nx-star-map-api: 1\r\n\
             Authorization: Bearer {}\r\n\r\n",
            person.token
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream
    }

    async fn status(&self) -> String {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        let request = b"GET /v1/status HTTP/1.1\r\nHost: a\r\n\r\n";
        stream.write_all(request).await.unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer).await;
        answer
    }
}

/// Read until `text` has come.
async fn read_until(stream: &mut TcpStream, text: &str) -> String {
    let mut read = Vec::new();
    loop {
        let mut piece = [0; 4096];
        let count = stream.read(&mut piece).await.unwrap();
        assert!(count > 0, "ended without {text}");
        read.extend_from_slice(&piece[..count]);
        let so_far = String::from_utf8_lossy(&read);
        if so_far.contains(text) {
            return so_far.into_owned();
        }
    }
}

#[tokio::test]
async fn streams_outlast_other_requests_and_take_none_of_their_connections() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let running = run(&community, 1).await;
    let mut streams = Vec::new();
    for _ in 0..STREAMS_EACH {
        let mut stream = running.open(&people[0]).await;
        read_until(&mut stream, "\"state\"").await;
        streams.push(stream);
    }
    assert!(running.status().await.contains("200 OK"));
    // Far longer than any request may take.
    let started = Clock::now();
    while started.elapsed() < Duration::from_secs(300) {
        read_until(&mut streams[0], "\"ping\"").await;
    }
    assert!(running.status().await.contains("200 OK"));

    // A fifth one takes the place of the first, which is closed properly.
    let mut fifth = running.open(&people[0]).await;
    read_until(&mut fifth, "\"state\"").await;
    let mut rest = String::new();
    streams[0].read_to_string(&mut rest).await.unwrap();
    assert!(rest.ends_with("0\r\n\r\n"), "{rest}");
}

#[tokio::test]
async fn stopping_closes_every_stream_at_once() {
    let community = Community::new().await;
    let people = community.people(1).await;
    tokio::time::resume();
    let running = run(&community, 5).await;
    let mut stream = running.open(&people[0]).await;
    read_until(&mut stream, "\"state\"").await;
    let started = Instant::now();
    running.stop.send(()).unwrap();
    let mut rest = String::new();
    stream.read_to_string(&mut rest).await.unwrap();
    assert!(rest.ends_with("0\r\n\r\n"), "{rest}");
    running.serving.await.unwrap();
    assert!(started.elapsed() < SECOND);
}

#[tokio::test]
async fn a_player_who_goes_away_is_noticed() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let running = run(&community, 5).await;
    let mut watcher = community.watch(&people[0]).await;
    watcher.state().await;
    let mut stream = running.open(&people[1]).await;
    read_until(&mut stream, "\"state\"").await;
    assert_eq!(watcher.online().await.len(), 2);
    let started = Clock::now();
    drop(stream);
    assert_eq!(watcher.online().await.len(), 1);
    assert!(started.elapsed() < GRACE + SECOND);
}

#[tokio::test]
async fn whoever_does_not_read_is_cut_off() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let mut watcher = community.watch(&people[0]).await;
    watcher.state().await;
    // Takes nothing at all, so that one line waits and then the next can't.
    let stuck = community.watch(&people[1]).await;
    assert_eq!(watcher.online().await.len(), 2);
    let started = Clock::now();
    while watcher.online().await.len() != 1 {}
    let waited = started.elapsed().as_secs();
    assert!(waited < 25 + 30 + 30 + 2, "{waited}");
    drop(stuck);
}

#[tokio::test]
async fn a_stopping_server_opens_no_streams() {
    let community = Community::new().await;
    let people = community.people(1).await;
    community.app.store().live().close();
    let bearer = format!("Bearer {}", people[0].token);
    let answer = community.stream_with(("authorization", &bearer)).await;
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
}
