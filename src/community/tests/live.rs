//! The live connection against a small server that says what a test wants.

use super::*;
use crate::{community::live::*, telemetry::SHARED_TELEMETRY};
use tokio::sync::mpsc;

/// What the server has for the live connection.
#[derive(Default)]
pub struct Script {
    /// Without it, this is a server from before there was one.
    pub known: bool,
    /// Said first on every stream.
    pub greeting: String,
    /// The open streams.
    streams: Vec<mpsc::UnboundedSender<Bytes>>,
    opened: usize,
    /// What it says to an app that is still there, instead of that all is well.
    here: Option<(u16, Value)>,
    /// So many of these get no answer at all.
    here_lost: usize,
    /// How long it takes to answer the others.
    here_takes: Duration,
    /// What it answers to a ship and a place, instead of accepting them.
    pub status: Option<Fault>,
    /// The same for how the player is doing.
    pub vitals: Option<Fault>,
    /// The same for a card.
    pub card: Option<(u16, &'static str)>,
}

struct Lines(mpsc::UnboundedReceiver<Bytes>);

impl hyper::body::Body for Lines {
    type Data = Bytes;
    type Error = std::io::Error;
    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        let line = self.0.poll_recv(context);
        line.map(|line| line.map(|line| Ok(hyper::body::Frame::data(line))))
    }
}

fn party(leader: &str) -> Value {
    json!({"code": "7KQ2MX", "leader": leader, "members": [
        {"id": "a1", "name": "Mira", "online": true},
        {"id": "a2", "name": "B\u{202e}o", "online": false},
    ]})
}

/// The party on a server that knows parties for hauls.
fn party_of(hauls: Value) -> Value {
    let mut party = party("a1");
    party["squads"] = json!([]);
    party["hauls"] = hauls;
    party
}

/// The party on a server that knows squads, with what it shows of the player.
pub fn squads(status: Value) -> Value {
    json!({"code": "7KQ2MX", "leader": "a1",
    "squads": [{"id": "s1", "name": "Al\u{202e}pha", "lead": "a2"}, {"id": "s2", "name": "Bravo", "lead": null}],
    "members": [
        {"id": "a1", "name": "Mira", "online": true, "squad": null, "status": status},
        {"id": "a2", "name": "Bo", "online": true, "squad": "s1",
            "status": {"ship": null, "place": ["Stanton", "Lor\u{7}ville"]}},
    ]})
}

/// What the page is told of sharing while it is off.
pub fn off(state: &str) -> Value {
    let state = if SHARED_TELEMETRY { state } else { "paused" };
    json!({"on": false, "state": state, "lingering": false, "elsewhere": false})
}

pub fn state_with(party: Value) -> String {
    let state = json!({"type": "state", "online": ["a1", "a2"], "visible": true, "party": party});
    format!("{state}\n")
}

fn state(online: &[&str]) -> String {
    let state = json!({"type": "state", "online": online, "visible": true, "party": null});
    format!("{state}\n")
}

impl Script {
    /// `None` if this one is never answered.
    pub fn here_time(&mut self) -> Option<Duration> {
        let Some(left) = self.here_lost.checked_sub(1) else {
            return Some(self.here_takes);
        };
        self.here_lost = left;
        None
    }

    pub fn answer(&mut self, line: &str, token: &str) -> Option<Response> {
        let answer = match line {
            _ if !self.known => {
                let new = line.contains("/v1/live") || line.contains("/v1/party");
                return new.then(|| {
                    json_answer(404, json!({"error": "not_found", "message": "Nothing."}))
                });
            }
            "GET /v1/live" => {
                let (sender, lines) = mpsc::unbounded_channel();
                let greeting = self.greeting.replace("TOKEN", token);
                sender.send(greeting.into()).unwrap();
                self.streams.push(sender);
                self.opened += 1;
                Body::new(Lines(lines)).into_response()
            }
            "POST /v1/live/here" => {
                let (status, answer) = self.here.clone().unwrap_or((200, json!({"open": true})));
                json_answer(status, answer)
            }
            "PUT /v1/live/status" | "PUT /v1/live/vitals" => match if line.ends_with("vitals") {
                &self.vitals
            } else {
                &self.status
            } {
                None => StatusCode::NO_CONTENT.into_response(),
                Some(Fault::Busy(seconds)) => {
                    let wait = [(header::RETRY_AFTER, seconds.to_string())];
                    let body = Json(json!({"error": "rate_limited", "message": "x"}));
                    (StatusCode::TOO_MANY_REQUESTS, wait, body).into_response()
                }
                Some(Fault::Status(status, body)) => {
                    (StatusCode::from_u16(*status).unwrap(), *body).into_response()
                }
                Some(_) => unreachable!("not scripted"),
            },
            "PUT /v1/live/card" => {
                let (status, body) = self.card.unwrap_or((204, ""));
                (StatusCode::from_u16(status).unwrap(), body).into_response()
            }
            "POST /v1/party/squads" | "DELETE /v1/party/squads/s1" => {
                json_answer(200, squads(json!(null)))
            }
            "PUT /v1/party/squads/s1" | "PUT /v1/party/members/a2/squad" => {
                json_answer(200, squads(json!(null)))
            }
            "PUT /v1/live/visible" | "DELETE /v1/party" => StatusCode::NO_CONTENT.into_response(),
            "POST /v1/party" | "POST /v1/party/join" => json_answer(200, party("a1")),
            "POST /v1/hauls/h1/party" => json_answer(200, party_of(json!(["h1", "h2"]))),
            "POST /v1/hauls/h2/party" => json_answer(200, party_of(json!(["../me"]))),
            "POST /v1/hauls/h3/party" => json_answer(
                403,
                json!({"error": "not_allowed", "message": "Not yours."}),
            ),
            "PUT /v1/party/leader" => json_answer(200, party("a2")),
            "DELETE /v1/party/members/a2" => json_answer(200, json!({"code": "?"})),
            _ => return None,
        };
        Some(answer)
    }
}

impl Fake {
    /// A server that has the live connection and greets with this.
    pub async fn live(greeting: &str) -> Self {
        let fake = Self::start().await;
        fake.greet(greeting);
        fake
    }

    pub fn greet(&self, greeting: &str) {
        let mut script = self.script();
        script.live.known = true;
        script.live.greeting = greeting.into();
    }

    pub fn say(&self, line: &str) {
        for stream in &self.script().live.streams {
            let _ = stream.send(line.to_owned().into());
        }
    }

    pub fn hang_up(&self) {
        self.script().live.streams.clear();
    }

    /// Streams that the companion hasn't closed.
    pub fn open_streams(&self) -> usize {
        let script = self.script();
        let streams = script.live.streams.iter();
        streams.filter(|stream| !stream.is_closed()).count()
    }

    pub fn opened(&self) -> usize {
        self.script().live.opened
    }
}

pub async fn eventually(what: &str, mut is_so: impl AsyncFnMut() -> bool) {
    let waiting = async {
        while !is_so().await {
            sleep(Duration::from_millis(5)).await;
        }
    };
    let waited = timeout(Duration::from_secs(30), waiting).await;
    waited.unwrap_or_else(|_| panic!("never: {what}"));
}

impl App {
    pub async fn live(&self) -> Value {
        self.act("GET", "/api/community/live", Value::Null).await
    }

    async fn online(&self) -> Value {
        self.live().await["online"].clone()
    }

    async fn sees(&self, online: &[&str]) {
        let expected = json!(online);
        eventually("online", async || self.online().await == expected).await;
    }

    pub async fn signed_in_live(name: &str, fake: &Fake) -> Self {
        let app = Self::new(name);
        app.community.start();
        app.sign_in(fake).await;
        app
    }
}

#[tokio::test]
async fn what_the_server_says_reaches_the_page() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::new("live");
    app.community.start();
    assert_eq!(app.live().await, Value::Null);
    app.sign_in(&fake).await;
    app.sees(&["a1"]).await;
    let expected = json!({"connected": true, "online": ["a1"], "visible": true, "party": null,
        "me": "a1", "share": off("off")});
    assert_eq!(app.live().await, expected);

    // In pieces, two at once, and with what only later versions understand.
    let line = json!({"type": "state", "online": ["a1", "a2"], "visible": false,
        "party": party("a1"), "ships": 5})
    .to_string();
    let (start, end) = line.split_at(30);
    fake.say("{\"type\":\"ping\"}\n{\"type\":\"weather\",\"sun\":1}\n");
    fake.say(start);
    fake.say(&format!("{end}\n{{\"type\":\"ping\"}}\n"));
    app.sees(&["a1", "a2"]).await;
    let live = app.live().await;
    assert_eq!(live["visible"], false);
    // Just as a server without squads says it.
    let bo = json!({"id": "a2", "name": "Bo", "online": false});
    assert_eq!(live["party"]["members"][1], bo);
    assert!(live["party"].get("squads").is_none() && live["ships"].is_null());
    assert_eq!(fake.opened(), 1);
}

#[tokio::test]
async fn signing_out_drops_the_stream_and_waits_for_nothing() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-out", &fake).await;
    app.sees(&["a1"]).await;
    assert_eq!(fake.open_streams(), 1);
    let started = Instant::now();
    let body = json!({"everywhere": false});
    let out = app.act("POST", "/api/community/sign-out", body).await;
    assert!(started.elapsed() < SILENCE);
    assert_eq!(out["message"], Value::Null);
    assert_eq!(app.live().await, Value::Null);
    eventually("closed", async || fake.open_streams() == 0).await;
    sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.opened(), 1, "nobody is signed in");

    // Whoever signs in next starts with nothing of the one before.
    fake.greet("");
    let path = App::approve(&fake, app.begin(&fake, Value::Null).await);
    app.browser(&path).await;
    eventually("opened", async || fake.opened() == 2).await;
    assert_eq!(app.live().await, Value::Null);
    fake.say(&state(&["a3"]));
    app.sees(&["a3"]).await;
}

#[tokio::test]
async fn an_older_server_is_left_alone() {
    let fake = Fake::start().await;
    let app = App::signed_in_live("live-old", &fake).await;
    eventually("asked", async || fake.seen("GET /v1/live") == 1).await;
    for _ in 0..3 {
        later(&app).await;
        refresh(&app).await;
    }
    sleep(Duration::from_millis(500)).await;
    assert_eq!(fake.seen("GET /v1/live"), 1);
    assert_eq!(app.live().await, Value::Null);
    let status = app.status().await;
    assert_eq!(
        (&status["state"], &status["message"]),
        (&json!("signed_in"), &Value::Null)
    );
}

#[tokio::test]
async fn a_broken_connection_comes_back_and_the_last_news_stays_meanwhile() {
    let fake = Fake::live(&state(&["a1", "a2"])).await;
    let app = App::signed_in_live("live-back", &fake).await;
    app.sees(&["a1", "a2"]).await;
    // Also when a proxy answers for a server that is being updated.
    fake.fault(Some(Fault::Status(404, "404 page not found")));
    fake.hang_up();
    eventually("lost", async || app.live().await["connected"] == false).await;
    assert_eq!(app.online().await, json!(["a1", "a2"]));
    assert_eq!(app.status().await["state"], "signed_in");
    app.community.0.live.last().as_mut().unwrap().lost = Instant::now().checked_sub(KEPT);
    let live = app.live().await;
    assert_eq!(
        (&live["online"], &live["connected"]),
        (&json!([]), &json!(false))
    );
    fake.greet(&state(&["a1"]));
    fake.fault(None);
    app.sees(&["a1"]).await;
    assert_eq!(app.live().await["connected"], true);
}

#[tokio::test]
async fn silence_ends_a_connection_even_if_something_trickles_in() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-silent", &fake).await;
    app.sees(&["a1"]).await;
    let first = Instant::now();
    while fake.opened() == 1 {
        fake.say(" ");
        sleep(Duration::from_millis(20)).await;
        assert!(first.elapsed() < SILENCE * 10);
    }
    assert!(first.elapsed() >= SILENCE - Duration::from_millis(100));
    // Lines, however little they say, keep it.
    let opened = fake.opened();
    let second = Instant::now();
    while second.elapsed() < SILENCE * 3 / 2 {
        fake.say("{\"type\":\"ping\"}\n");
        sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(fake.opened(), opened);
}

#[tokio::test]
async fn nonsense_never_reaches_the_page() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-wrong", &fake).await;
    app.sees(&["a1"]).await;
    let mut long = party("a1");
    long["members"] = json!(vec![party("a1")["members"][0].clone(); PARTY_LIMIT + 1]);
    let (mut many_squads, mut same_squad, mut odd_squad) = (party("a1"), party("a1"), party("a1"));
    let squad = |id: String| json!({"id": id, "name": "x", "lead": null});
    let many = (0..=SQUAD_LIMIT).map(|number| squad(format!("s{number}")));
    many_squads["squads"] = many.collect();
    same_squad["squads"] = json!([squad("s1".into()), squad("s1".into())]);
    odd_squad["squads"] = json!([squad("../me".into())]);
    let with_party = |party: Value| {
        json!({"type": "state", "online": ["bad"], "visible": true, "party": party}).to_string()
    };
    for wrong in [
        "<html>".into(),
        "[]".into(),
        "{}".into(),
        r#"{"type":"state"}"#.into(),
        r#"{"type":"state","online":["a/b"],"visible":true,"party":null}"#.into(),
        r#"{"type":"state","online":["TOKEN"],"visible":true,"party":null}"#.into(),
        with_party(json!({"code": "a b", "leader": "a1", "members": []})),
        with_party(json!({"code": "7KQ2MX", "leader": "../me", "members": []})),
        with_party(long),
        with_party(many_squads),
        with_party(same_squad),
        with_party(odd_squad),
        state(&vec!["a1"; ONLINE_LIMIT + 1]),
        "x".repeat(LINE_LIMIT + 100_000),
    ] {
        let short: String = wrong.chars().take(80).collect();
        let before = fake.opened();
        fake.greet(&format!("{wrong}\n"));
        fake.hang_up();
        // Each one ends the connection that said it.
        eventually(&short, async || fake.opened() >= before + 2).await;
        assert_eq!(app.online().await, json!(["a1"]), "{short}");
        fake.greet(&state(&["a1"]));
        eventually(&short, async || app.live().await["connected"] == true).await;
        sleep(HEALTHY).await;
    }
    // As many as may be are still fine.
    fake.say(&state(&vec!["a2"; ONLINE_LIMIT]));
    let all = json!(vec!["a2"; ONLINE_LIMIT]);
    eventually("all", async || app.online().await == all).await;
}

#[tokio::test]
async fn a_server_that_never_stops_talking_does_not_stop_the_app() {
    let fake = Fake::live(&"{\"type\":\"ping\"}\n".repeat(100_000)).await;
    let app = App::signed_in_live("live-flood", &fake).await;
    eventually("opened", async || fake.opened() == 1).await;
    let started = Instant::now();
    app.live().await;
    let body = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", body).await;
    assert!(started.elapsed() < SILENCE);
    eventually("closed", async || fake.open_streams() == 0).await;
}

#[tokio::test]
async fn the_stream_notices_that_the_sign_in_has_ended() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-ended", &fake).await;
    app.sees(&["a1"]).await;
    fake.script().tokens.clear();
    fake.hang_up();
    let status = app.until("signed_out").await;
    assert!(status["message"].as_str().unwrap().contains("has ended"));
    assert_eq!(app.live().await, Value::Null);
    eventually("deleted", async || app.keyring.entry().is_none()).await;
}

#[tokio::test]
async fn a_server_that_wants_rest_gets_it() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-busy", &fake).await;
    app.sees(&["a1"]).await;
    fake.fault(Some(Fault::Busy(1)));
    fake.hang_up();
    let asked = fake.seen("GET /v1/live");
    eventually("asked", async || fake.seen("GET /v1/live") > asked).await;
    fake.fault(None);
    let started = Instant::now();
    app.community.0.live.hurry();
    eventually("back", async || app.live().await["connected"] == true).await;
    assert!(started.elapsed() > Duration::from_millis(900));
}

#[tokio::test]
async fn the_waits_grow_and_differ() {
    let mut seen = Vec::new();
    for failures in 1..40 {
        let longest = (FIRST_WAIT * 2u32.saturating_pow(failures).min(1 << 20)).min(LONGEST_WAIT);
        for _ in 0..50 {
            let wait = wait_after(failures);
            assert!(
                (FIRST_WAIT..=longest).contains(&wait),
                "{failures}: {wait:?}"
            );
            seen.push(wait);
        }
    }
    let last = &seen[seen.len() - 500..];
    assert!(last.iter().max().unwrap() > &(LONGEST_WAIT * 3 / 4));
    assert!(last.iter().min().unwrap() < &(LONGEST_WAIT / 4));
}

#[tokio::test]
async fn parties_are_passed_on_and_shown_at_once() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-party", &fake).await;
    app.sees(&["a1"]).await;
    let sent = || fake.script().sent.last().cloned().unwrap();

    let made = app.act("POST", "/api/community/party", Value::Null).await;
    assert_eq!(made["party"]["code"], "7KQ2MX");
    assert_eq!(made["party"]["members"][1]["name"], "Bo");
    assert_eq!(app.live().await, made);
    let body = json!({"id": "a2"});
    let led = app.act("PUT", "/api/community/party/leader", body.clone());
    assert_eq!(led.await["party"]["leader"], "a2");
    assert_eq!(sent(), ("PUT /v1/party/leader".into(), body));
    // An answer that makes no sense changes nothing here.
    app.refused("DELETE", "/api/community/party/members/a2", Value::Null)
        .await;
    assert_eq!(app.live().await["party"]["leader"], "a2");
    let left = app.act("DELETE", "/api/community/party", Value::Null);
    assert_eq!(left.await["party"], Value::Null);
    let body = json!({"code": "7kq-2mx"});
    let joined = app.act("POST", "/api/community/party/join", body.clone());
    assert_eq!(joined.await["party"]["leader"], "a1");
    assert_eq!(sent(), ("POST /v1/party/join".into(), body));
    let body = json!({"visible": false});
    let hidden = app.act("PUT", "/api/community/live/visible", body.clone());
    assert_eq!(hidden.await["visible"], false);
    assert_eq!(sent(), ("PUT /v1/live/visible".into(), body));

    let before = fake.script().sent.len();
    for id in ["..%2Fme", "a%3Fb"] {
        let path = format!("/api/community/party/members/{id}");
        app.refused("DELETE", &path, Value::Null).await;
    }
    let body = json!({"id": "../me"});
    app.refused("PUT", "/api/community/party/leader", body)
        .await;
    let body = json!({"code": "x".repeat(NAME_LIMIT + 1)});
    app.refused("POST", "/api/community/party/join", body).await;
    assert_eq!(fake.script().sent.len(), before);
}

impl App {
    /// The answer to this if `meanwhile` happens while it is on its way.
    async fn act_while(
        &self,
        fake: &Fake,
        (method, path, body): (&str, &str, Value),
        meanwhile: impl AsyncFnOnce(),
    ) -> Value {
        let hold = Arc::new(Notify::new());
        fake.script().hold = Some(hold.clone());
        let asked = || fake.seen("/party") + fake.seen("/v1/live/visible");
        let before = asked();
        let answering = self.act(method, path, body);
        let (answer, ()) = tokio::join!(answering, async {
            eventually("asked", async || asked() > before).await;
            // Only that waits.
            fake.script().hold = None;
            meanwhile().await;
            hold.notify_waiters();
        });
        answer
    }

    /// The server says this, with somebody online who wasn't before. The same again
    /// if the stream breaks off, on a slow PC.
    async fn hears(&self, fake: &Fake, party: &Value, who: &str) {
        let state = json!({"type": "state", "online": [who], "visible": true, "party": party});
        fake.greet(&format!("{state}\n"));
        fake.say(&format!("{state}\n"));
        self.sees(&[who]).await;
    }
}

#[tokio::test]
async fn a_late_answer_does_not_undo_what_the_stream_has_said_since() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-late", &fake).await;
    app.sees(&["a1"]).await;
    // Somebody has switched back.
    let hide = (
        "PUT",
        "/api/community/live/visible",
        json!({"visible": false}),
    );
    let newer = async || app.hears(&fake, &Value::Null, "a2").await;
    let answer = app.act_while(&fake, hide, newer).await;
    assert_eq!(answer["visible"], true);
    assert_eq!(answer, app.live().await);
}

#[tokio::test]
async fn whoever_changes_their_party_is_answered_with_that_party() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-own-party", &fake).await;
    app.sees(&["a1"]).await;
    let start = || {
        (
            "POST",
            "/api/community/hauls/h1/party",
            json!({"expect": "start"}),
        )
    };
    let make = || ("POST", "/api/community/party", Value::Null);
    let leave = || ("DELETE", "/api/community/party", Value::Null);
    let theirs = json!({"code": "OTHER2", "leader": "a2", "members": []});
    let mut count = 0;
    for (asking, code) in [
        (start(), json!("7KQ2MX")),
        (make(), json!("7KQ2MX")),
        (leave(), Value::Null),
    ] {
        // One from before that, or the party has ended since, or it is another one.
        for meanwhile in [Value::Null, theirs.clone()] {
            count += 1;
            let who = format!("n{count}");
            let news = async || app.hears(&fake, &meanwhile, &who).await;
            let answer = app.act_while(&fake, asking.clone(), news).await;
            assert_eq!(answer["party"]["code"], code);
            // The rest is the newest there is.
            assert_eq!(answer["online"], json!([who]));
            assert_eq!(app.live().await["party"], meanwhile);
        }
    }

    // Also if it was too long ago that anything else was heard.
    let lost = Instant::now().checked_sub(KEPT);
    app.community.0.live.last().as_mut().unwrap().lost = lost;
    let (method, path, body) = start();
    let answer = app.act(method, path, body).await;
    assert_eq!(answer["party"]["hauls"], json!(["h1", "h2"]));
    assert_eq!(answer["online"], json!([]));
}

#[tokio::test]
async fn a_party_is_shown_before_anything_else_is_known() {
    let fake = Fake::live("").await;
    let app = App::signed_in_live("live-first-party", &fake).await;
    let party = app.act("POST", "/api/community/party", Value::Null).await;
    assert_eq!(party["party"]["code"], "7KQ2MX");
    assert_eq!(party["visible"], Value::Null);
    assert_eq!(app.live().await, Value::Null);
}

#[tokio::test]
async fn a_party_is_shown_to_nobody_who_has_signed_in_since() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-whose-party", &fake).await;
    app.sees(&["a1"]).await;
    let start = ("POST", "/api/community/hauls/h1/party", Value::Null);
    let answer = app.act_while(&fake, start, async || {
        let body = json!({"everywhere": false});
        let before = fake.script().tokens.clone();
        app.act("POST", "/api/community/sign-out", body).await;
        let path = App::approve(&fake, app.begin(&fake, Value::Null).await);
        app.browser(&path).await;
        app.sees(&["a1"]).await;
        // The server did it before the sign-out, but the answer took longer.
        fake.script().tokens.extend(before);
    });
    let answer = answer.await;
    assert_eq!(answer["online"], json!(["a1"]));
    assert_eq!(answer["party"], Value::Null);
}

#[tokio::test]
async fn the_server_hears_what_the_page_expects_of_a_hauls_party() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-expect", &fake).await;
    let path = "/api/community/hauls/h1/party";
    let sent = || {
        let sent = fake.script().sent.clone();
        let mut sent = sent.into_iter().filter(|(line, _)| line.contains("/party"));
        let last = sent.next_back().map(|(_, body)| body);
        (last, sent.count())
    };
    for (count, (asked, passed_on)) in [
        (json!({"expect": "start"}), json!({"expect": "start"})),
        (json!({"expect": "join", "x": 1}), json!({"expect": "join"})),
        // The server refuses null.
        (json!({"expect": null}), Value::Null),
        (json!({}), Value::Null),
        (Value::Null, Value::Null),
    ]
    .into_iter()
    .enumerate()
    {
        let answer = app.act("POST", path, asked).await;
        assert_eq!(answer["party"]["hauls"], json!(["h1", "h2"]));
        assert_eq!(sent(), (Some(passed_on), count));
    }
    // What isn't understood must not start or join anything.
    let before = sent();
    for odd in [json!({"expect": "leave"}), json!({"expect": 1}), json!("x")] {
        let (status, answer) = app.send("POST", path, odd).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(answer["code"], "bad_request");
    }
    assert_eq!(sent(), before);
}

#[tokio::test]
async fn a_refusal_of_a_hauls_party_comes_with_its_code() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-refusals", &fake).await;
    app.sees(&["a1"]).await;
    let path = "/api/community/hauls/h1/party";
    let refused = async |path: &str| {
        let (status, answer) = app.send("POST", path, json!({"expect": "join"})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!answer["error"].as_str().unwrap().is_empty());
        answer
    };
    let changed = r#"{"error": "party_changed", "message": "Look again first."}"#;
    for (status, body, code) in [
        (409, changed, "party_changed"),
        (409, r#"{"error": "haul_closed"}"#, "haul_closed"),
        (404, r#"{"error": "not_found"}"#, "not_found"),
        (403, r#"{"error": "not_allowed"}"#, "not_allowed"),
        (429, r#"{"error": "rate_limited"}"#, "rate_limited"),
        (502, "", "unreachable"),
    ] {
        fake.fault(Some(Fault::Status(status, body)));
        let answer = refused(path).await;
        assert_eq!(answer["code"], code);
        if code == "party_changed" {
            let expected = json!({"error": "Look again first.", "code": code});
            assert_eq!(answer, expected);
        }
    }
    fake.fault(None);
    let other = refused("/api/community/hauls/..%2Fme/party").await;
    assert_eq!(other["code"], "not_found");
    let body = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", body).await;
    assert_eq!(refused(path).await["code"], "signed_out");
}

#[tokio::test]
async fn whoever_could_not_hide_is_told_that_they_may_be_seen() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-hide", &fake).await;
    app.sees(&["a1"]).await;
    let path = "/api/community/live/visible";
    let told = "Others may still see that you're online.";
    let refused = r#"{"error": "not_allowed", "message": "You still appear offline."}"#;
    for fault in [
        Fault::Busy(5),
        Fault::Status(502, "bad gateway"),
        Fault::Status(403, refused),
    ] {
        fake.fault(Some(fault));
        let hiding = app.refused("PUT", path, json!({"visible": false})).await;
        assert!(hiding.ends_with(told), "{hiding}");
        let showing = app.refused("PUT", path, json!({"visible": true})).await;
        assert!(!showing.contains(told), "{showing}");
        assert_eq!(app.live().await["visible"], true);
    }
    // The server says it best itself.
    let showing = app.refused("PUT", path, json!({"visible": true})).await;
    assert_eq!(showing, "You still appear offline.");
}

const HERE: &str = "POST /v1/live/here";

#[tokio::test]
async fn the_app_says_that_it_is_here_only_while_it_has_a_stream() {
    let fake = Fake::live("").await;
    let app = App::signed_in_live("live-here", &fake).await;
    let started = Instant::now();
    eventually("said", async || fake.seen(HERE) >= 4).await;
    assert!(started.elapsed() >= HERE_EVERY * 4);
    assert_eq!(fake.opened(), 1);

    // Not while there is none, nor after signing out.
    fake.fault(Some(Fault::Status(503, "")));
    fake.hang_up();
    eventually("lost", async || fake.open_streams() == 0).await;
    sleep(HERE_EVERY).await;
    let said = fake.seen(HERE);
    sleep(HERE_EVERY * 4).await;
    assert_eq!(fake.seen(HERE), said);
    fake.fault(None);
    eventually("back", async || fake.open_streams() == 1).await;
    let body = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", body).await;
    let said = fake.seen(HERE);
    sleep(HERE_EVERY * 4).await;
    assert_eq!(fake.seen(HERE), said);
}

#[tokio::test]
async fn nothing_that_goes_wrong_with_saying_here_matters() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-here-wrong", &fake).await;
    app.sees(&["a1"]).await;
    let refused = |code: &str| json!({"error": code, "message": "No."});
    for (status, answer, asks_on) in [
        (500, json!(null), true),
        (429, refused("rate_limited"), true),
        (401, refused("signed_out"), true),
        (426, refused("update_required"), true),
        (404, json!("404 page not found"), true),
        (200, json!([]), true),
        // A server that has streams but doesn't know this.
        (404, refused("not_found"), false),
    ] {
        fake.script().live.here = Some((status, answer.clone()));
        fake.say("{\"type\":\"ping\"}\n");
        let before = fake.seen(HERE);
        if asks_on {
            eventually("asks on", async || fake.seen(HERE) > before + 1).await;
        } else {
            // One may have been on its way.
            eventually("asks", async || fake.seen(HERE) > before).await;
            sleep(HERE_EVERY * 5).await;
            assert!(fake.seen(HERE) <= before + 2);
        }
        assert_eq!(fake.opened(), 1, "{status} {answer}");
        let live = app.live().await;
        assert_eq!(live["connected"], true, "{status} {answer}");
        let status = app.status().await;
        let expected = (&json!("signed_in"), &Value::Null);
        assert_eq!((&status["state"], &status["message"]), expected);
    }
    // And the next check of the account isn't put off by any of it.
    let asked = fake.seen("GET /v1/me");
    later(&app).await;
    refresh(&app).await;
    assert_eq!(fake.seen("GET /v1/me"), asked + 1);
}

/// What a party is told of a server that has gone silent.
const NOTICED: Duration = QUIET.saturating_add(ANSWERED_BY);

#[tokio::test]
async fn a_party_soon_notices_a_silent_server() {
    let fake = Fake::live(&state_with(party("a1"))).await;
    let app = App::signed_in_live("live-gone", &fake).await;
    let connected = async |is: bool| {
        let what = format!("connected: {is}");
        eventually(&what, async || app.live().await["connected"] == is).await;
    };
    connected(true).await;
    fake.fault(Some(Fault::Silent));
    let started = Instant::now();
    connected(false).await;
    let took = started.elapsed();
    let least = NOTICED - HERE_EVERY * 2;
    assert!(took >= least && took < SILENCE - HERE_EVERY * 5, "{took:?}");
    // The last news stays for a while, and it is tried again as ever.
    assert!(app.live().await["party"].is_object());
    fake.fault(None);
    connected(true).await;
}

#[tokio::test]
async fn without_a_party_silence_takes_as_long_as_ever() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-gone-alone", &fake).await;
    app.sees(&["a1"]).await;
    fake.fault(Some(Fault::Silent));
    sleep(NOTICED + HERE_EVERY * 5).await;
    assert_eq!(app.live().await["connected"], true);
}

#[tokio::test]
async fn any_sign_of_life_keeps_the_connection_of_a_party() {
    let fake = Fake::live(&state_with(party("a1"))).await;
    let app = App::signed_in_live("live-signs", &fake).await;
    eventually("party", async || app.live().await["party"].is_object()).await;
    // Whatever the answer is.
    let busy = json!({"error": "rate_limited", "message": "No."});
    fake.script().live.here = Some((429, busy));
    sleep(NOTICED + HERE_EVERY * 5).await;
    assert_eq!(fake.opened(), 1);
    // One request that gets lost, after the one that is sent now and then.
    fake.say("{\"type\":\"ping\"}\n");
    fake.script().live.here_lost = 2;
    sleep(NOTICED + HERE_EVERY * 5).await;
    assert_eq!(fake.script().live.here_lost, 0);
    assert_eq!(fake.opened(), 1);
    // Or no answer, but the stream goes on.
    fake.script().live.here_lost = usize::MAX;
    let started = Instant::now();
    while started.elapsed() < SILENCE {
        fake.say("{\"type\":\"ping\"}\n");
        // It comes while the server is being asked.
        sleep(QUIET + ANSWERED_BY / 2).await;
    }
    assert_eq!(fake.opened(), 1);
    assert_eq!(app.live().await["connected"], true);
}

#[tokio::test]
async fn a_slow_server_is_not_taken_for_gone_again_and_again() {
    let fake = Fake::live(&state_with(party("a1"))).await;
    fake.script().live.here_takes = ANSWERED_BY * 2;
    let app = App::signed_in_live("live-slow", &fake).await;
    eventually("again", async || fake.opened() == 2).await;
    for _ in 0..3 {
        // It is asked in between, and answers late.
        sleep(NOTICED + ANSWERED_BY * 2).await;
        fake.say("{\"type\":\"ping\"}\n");
    }
    assert_eq!(fake.opened(), 2);

    // Once it is quick again, it is soon noticed again if it is gone.
    fake.script().live.here_takes = Duration::ZERO;
    let (started, asked) = (Instant::now(), fake.seen(HERE));
    sleep(QUIET * 2).await;
    // But it isn't asked any more often because nothing comes by itself.
    let most = started.elapsed().as_millis() / HERE_EVERY.as_millis() + 2;
    assert!(fake.seen(HERE) - asked <= most as usize);
    fake.say("{\"type\":\"ping\"}\n");
    fake.fault(Some(Fault::Silent));
    let started = Instant::now();
    eventually("gone", async || app.live().await["connected"] == false).await;
    let took = started.elapsed();
    assert!(took < NOTICED + ANSWERED_BY, "{took:?}");
}

#[tokio::test]
async fn a_stream_that_the_server_has_closed_is_opened_again() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-closed", &fake).await;
    app.sees(&["a1"]).await;
    // The proxy still holds it open, and says nothing of it.
    fake.script().live.here = Some((200, json!({"open": false})));
    let started = Instant::now();
    eventually("again", async || fake.opened() == 2).await;
    assert!(started.elapsed() < SILENCE);
}

#[tokio::test]
async fn a_computer_that_wakes_up_connects_again_at_once() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-wake", &fake).await;
    app.sees(&["a1"]).await;
    let live = &app.community.0.live;
    let sleep_for = |seconds| *live.slept.lock().unwrap() += Duration::from_secs(seconds);
    let started = Instant::now();
    sleep_for(3600);
    eventually("again", async || fake.opened() == 2).await;
    assert!(started.elapsed() < SILENCE / 2, "{:?}", started.elapsed());
    // A moment is no sleep.
    sleep_for(5);
    for _ in 0..10 {
        fake.say("{\"type\":\"ping\"}\n");
        sleep(LOOK_EVERY).await;
    }
    assert_eq!(fake.opened(), 2);
}

#[tokio::test]
async fn waking_up_also_ends_a_long_wait() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-wake-wait", &fake).await;
    app.sees(&["a1"]).await;
    fake.fault(Some(Fault::Status(503, "")));
    fake.hang_up();
    // By now the next wait can take five seconds.
    let asked = || fake.seen("GET /v1/live");
    eventually("many tries", async || asked() >= 8).await;
    // Often while a try is just failing.
    fake.fault(None);
    *app.community.0.live.slept.lock().unwrap() += Duration::from_secs(3600);
    let started = Instant::now();
    eventually("back", async || app.live().await["connected"] == true).await;
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn a_refused_party_code_slows_nothing_else() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-codes", &fake).await;
    app.sees(&["a1"]).await;
    fake.fault(Some(Fault::Busy(60)));
    let body = json!({"code": "ABC234"});
    app.refused("POST", "/api/community/party/join", body).await;
    fake.fault(None);
    let asked = fake.seen("GET /v1/me");
    later(&app).await;
    assert_eq!(refresh(&app).await["state"], "signed_in");
    assert_eq!(fake.seen("GET /v1/me"), asked + 1);
    assert_eq!(app.live().await["connected"], true);
}

#[tokio::test]
async fn a_sleep_is_noticed_even_if_the_connection_breaks_as_it_ends() {
    let live = Live::default();
    let mut looked = live.clock();
    // Nothing yet, then a sleep, and what waited is given up before it looks.
    let look = timeout(LOOK_EVERY / 4, live.woken(&mut looked)).await;
    assert!(look.is_err());
    *live.slept.lock().unwrap() += Duration::from_secs(3600);
    let look = timeout(LOOK_EVERY / 4, live.woken(&mut looked)).await;
    assert!(look.is_ok());
    // Only once.
    let look = timeout(LOOK_EVERY * 5, live.woken(&mut looked)).await;
    assert!(look.is_err());
}

#[tokio::test]
async fn parties_for_hauls_reach_the_page_from_a_server_that_knows_them() {
    let fake = Fake::live(&state(&["a1"])).await;
    let app = App::signed_in_live("live-hauls", &fake).await;
    app.sees(&["a1"]).await;
    assert_eq!(app.live().await.get("haul_parties"), None);
    fake.say(&state_with(party("a1")));
    eventually("party", async || app.live().await["party"].is_object()).await;
    assert_eq!(app.live().await["party"].get("hauls"), None);

    let knowing = |party: Value, haul_parties: Value| {
        let state = json!({"type": "state", "online": ["a1"], "visible": true, "party": party,
            "haul_parties": haul_parties});
        format!("{state}\n")
    };
    fake.say(&knowing(Value::Null, json!([])));
    let is_known = async || app.live().await.get("haul_parties") == Some(&json!([]));
    eventually("known", is_known).await;
    let others = json!([{"haul": "h1", "members": 3}, {"haul": "h2", "members": 1}]);
    let mut told = others.clone();
    told[0]["who"] = json!(["a2"]);
    fake.say(&knowing(party_of(json!([])), told));
    let shown = async || app.live().await["haul_parties"] == others;
    eventually("told", shown).await;
    assert_eq!(app.live().await["party"]["hauls"], json!([]));

    // Joining is shown at once.
    let path = |haul: &str| format!("/api/community/hauls/{haul}/party");
    let joined = app.act("POST", &path("h1"), Value::Null).await;
    assert_eq!(joined["party"]["hauls"], json!(["h1", "h2"]));
    assert_eq!(app.live().await, joined);
    let sent = fake.script().sent.last().cloned();
    assert_eq!(sent, Some(("POST /v1/hauls/h1/party".into(), Value::Null)));
    // Nonsense and refusals change nothing.
    app.refused("POST", &path("h2"), Value::Null).await;
    let refused = app.refused("POST", &path("h3"), Value::Null).await;
    assert_eq!(refused, "Not yours.");
    let before = fake.script().sent.len();
    app.refused("POST", &path("..%2Fme"), Value::Null).await;
    assert_eq!(fake.script().sent.len(), before);
    assert_eq!(app.live().await, joined);

    // Without a connection, nobody knows for long.
    fake.fault(Some(Fault::Status(503, "")));
    fake.hang_up();
    eventually("lost", async || app.live().await["connected"] == false).await;
    assert_eq!(app.live().await["haul_parties"], others);
    app.community.0.live.last().as_mut().unwrap().lost = Instant::now().checked_sub(KEPT);
    assert_eq!(app.live().await["haul_parties"], json!([]));
}

#[tokio::test]
async fn nonsense_about_parties_for_hauls_never_reaches_the_page() {
    let good = |party: Value, haul_parties: Value| {
        json!({"type": "state", "online": ["a1"], "visible": true, "party": party,
            "haul_parties": haul_parties})
    };
    let entries = |count: usize| -> Vec<Value> {
        let ids = 0..count;
        ids.map(|id| json!({"haul": format!("h{id}"), "members": 1}))
            .collect()
    };
    let ids = |count: usize| (0..count).map(|id| format!("h{id}")).collect::<Vec<_>>();
    let none = || Value::Null;
    for (line, is_fine) in [
        (good(none(), json!(entries(HAUL_LIMIT))), true),
        (good(party_of(json!(ids(HAUL_LIMIT))), json!([])), true),
        (
            good(none(), json!([{"haul": "h1", "members": PARTY_LIMIT}])),
            true,
        ),
        (good(none(), json!(entries(HAUL_LIMIT + 1))), false),
        (good(party_of(json!(ids(HAUL_LIMIT + 1))), json!([])), false),
        (good(party_of(json!(["a/b"])), json!([])), false),
        (good(party_of(json!(["h1", "h1"])), json!([])), false),
        (good(party_of(json!("h1")), json!([])), false),
        (
            good(none(), json!([{"haul": "../me", "members": 1}])),
            false,
        ),
        (good(none(), json!([{"haul": "h1", "members": -1}])), false),
        (
            good(none(), json!([{"haul": "h1", "members": PARTY_LIMIT + 1}])),
            false,
        ),
        (good(none(), json!([{"haul": "h1"}])), false),
        (
            good(
                none(),
                json!([{"haul": "h1", "members": 1}, {"haul": "h1", "members": 2}]),
            ),
            false,
        ),
    ] {
        let mut short = line.to_string();
        short.truncate(200);
        assert_eq!(News::read(line).is_some(), is_fine, "{short}");
    }
}
