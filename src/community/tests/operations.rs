//! Operations against a small server that keeps to the shapes of the real one.

use super::live::eventually;
use super::*;
use crate::community::hauls::{ASK_EVERY, NEWS_EVERY};

const OPERATIONS: &str = "/api/community/operations";
const LIST: &str = "GET /v1/operations ";
const ONE: &str = "GET /v1/operations/o1 ";
/// Long enough for whatever shouldn't happen.
const A_WHILE: Duration = Duration::from_millis(400);
/// The server's time, far from any clock of this computer.
const NOW: u64 = 1_000_000_000;
const HOUR: u64 = 3_600_000;

/// What the server has of operations.
#[derive(Default)]
pub struct Script {
    /// Without it, this is a server from before there were any.
    known: bool,
    revision: u64,
    /// How often it was restored from a backup.
    restores: u32,
    operations: Vec<Value>,
    /// Answers to requests with this in them, instead of the right one.
    wrong: Option<(&'static str, Fault)>,
    /// Answers with this to the next requests for the list.
    says: Option<Value>,
    /// Answers with this to the next change.
    says_to_change: Option<Value>,
}

impl Script {
    fn epoch(&self) -> String {
        format!("e{}", self.restores)
    }

    fn full(&self, operation: &Value) -> Value {
        let mut answer = operation.clone();
        answer["epoch"] = json!(self.epoch());
        answer["now"] = json!(NOW);
        answer
    }

    fn summary(operation: &Value) -> Value {
        let mut summary = operation.clone();
        let fields = summary.as_object_mut().unwrap();
        fields.remove("description");
        fields.remove("signups");
        summary
    }

    fn list(&self) -> Value {
        let end = |it: &Value| {
            it["starts_at"].as_u64().unwrap() + it["minutes"].as_u64().unwrap() * 60_000
        };
        let mut all: Vec<_> = self.operations.iter().collect();
        all.sort_by_key(|it| it["starts_at"].as_u64());
        let upcoming = all.iter().filter(|it| end(it) > NOW);
        let past = all.iter().rev().filter(|it| end(it) <= NOW);
        json!({"epoch": self.epoch(), "revision": self.revision, "now": NOW,
            "upcoming": upcoming.map(|it| Self::summary(it)).collect::<Vec<_>>(),
            "past": past.map(|it| Self::summary(it)).collect::<Vec<_>>()})
    }

    /// Something has changed.
    fn raise(&mut self, at: usize) {
        self.revision += 1;
        let changes = self.operations[at]["changes"].as_u64().unwrap();
        self.operations[at]["changes"] = json!(changes + 1);
    }

    pub fn answer(&mut self, line: &str, body: &Value) -> Option<Response> {
        let (method, path) = line.split_once(' ')?;
        let rest = path.strip_prefix("/v1/operations")?;
        let refuse =
            |status, code: &str| json_answer(status, json!({"error": code, "message": "No."}));
        if !self.known {
            return Some(refuse(404, "not_found"));
        }
        let with_space = format!("{line} ");
        match self.wrong.clone() {
            Some((at, Fault::Status(status, body))) if with_space.contains(at) => {
                return Some((StatusCode::from_u16(status).unwrap(), body).into_response());
            }
            Some((at, Fault::Busy(seconds))) if with_space.contains(at) => {
                let wait = [(header::RETRY_AFTER, seconds.to_string())];
                let body = Json(json!({"error": "rate_limited", "message": "x"}));
                return Some((StatusCode::TOO_MANY_REQUESTS, wait, body).into_response());
            }
            _ => {}
        }
        if method != "GET"
            && let Some(answer) = self.says_to_change.take()
        {
            return Some(json_answer(200, answer));
        }
        let mut path = rest.split('/').skip(1);
        let Some(id) = path.next() else {
            if method == "GET" {
                let list = self.says.clone().unwrap_or_else(|| self.list());
                return Some(json_answer(200, list));
            }
            let number = self.operations.len() + 1;
            let mut made = operation(&format!("o{number}"), NOW + 5 * HOUR);
            made["title"] = body["title"].clone();
            self.operations.push(made);
            self.raise(number - 1);
            let made = self.full(&self.operations[number - 1]);
            return Some(json_answer(201, made));
        };
        let Some(at) = self.operations.iter().position(|it| it["id"] == id) else {
            return Some(refuse(404, "not_found"));
        };
        let operation = &mut self.operations[at];
        match (method, path.next()) {
            ("GET", None) => {}
            ("PUT", None) => {
                operation["title"] = body["title"].clone();
                self.raise(at);
            }
            ("DELETE", None) => {
                if operation["cancelled_at"].is_null() {
                    return Some(refuse(409, "operation_open"));
                }
                self.operations.remove(at);
                self.revision += 1;
                return Some(StatusCode::NO_CONTENT.into_response());
            }
            ("PUT", Some("cancel")) => {
                operation["cancelled_at"] = json!(NOW);
                self.raise(at);
            }
            ("PUT", Some("signup")) => {
                operation["mine"] = json!({"answer": body["answer"], "role": body["role"],
                    "ship": body["ship"], "reserve": null, "signed_for": body["starts_at"]});
                self.raise(at);
            }
            ("DELETE", Some("signup")) => {
                operation["mine"] = Value::Null;
                self.raise(at);
            }
            ("DELETE", Some("signups")) => {
                operation["signups"] = json!([]);
                self.raise(at);
            }
            _ => unreachable!("{line}"),
        }
        Some(json_answer(200, self.full(&self.operations[at])))
    }
}

fn operation(id: &str, starts_at: u64) -> Value {
    json!({"id": id, "version": 1, "changes": 1, "title": format!("Operation {id}"),
        "place": "Everus Harbor", "starts_at": starts_at, "minutes": 60,
        "creator": {"id": "a2", "name": "Bo"}, "cancelled_at": null,
        "roles": [{"id": "r1", "name": "Gunners", "places": 2, "going": 0},
            {"id": "r2", "name": "Pilots", "places": null, "going": 0}],
        "maybe": 0, "mine": null, "description": "Bring ammo.", "signups": []})
}

impl Fake {
    /// A server with a live connection and these operations.
    async fn operations(operations: Vec<Value>) -> Self {
        let fake = Self::start().await;
        {
            let mut script = fake.script();
            script.operations.known = true;
            script.operations.revision = 7;
            script.operations.operations = operations;
        }
        fake.tell_of_operations();
        fake
    }

    /// Say on the live connection which revision there is now.
    fn tell_of_operations(&self) {
        let revision = self.script().operations.revision;
        let state = json!({"type": "state", "online": ["a1"], "visible": true,
            "party": null, "hauls": 1, "operations": revision});
        let line = format!("{state}\n");
        self.greet(&line);
        self.say(&line);
    }

    /// Somebody else changes something of the first operation.
    fn change(&self, field: &str, value: Value) {
        {
            let mut script = self.script();
            script.operations.operations[0][field] = value;
            script.operations.raise(0);
        }
        self.tell_of_operations();
    }

    fn wrong_for(&self, wrong: Option<(&'static str, Fault)>) {
        self.script().operations.wrong = wrong;
    }

    fn last_sent(&self) -> (String, Value) {
        let script = self.script();
        let changes = script.sent.iter().rev();
        let mut changes = changes.filter(|(line, _)| !line.starts_with("GET"));
        changes.next().cloned().unwrap()
    }
}

impl App {
    async fn operations(&self) -> Value {
        self.act("GET", OPERATIONS, Value::Null).await
    }

    async fn operations_become(&self, state: &str) -> Value {
        eventually(state, async || self.operations().await["state"] == state).await;
        self.operations().await
    }

    /// Until the page has what the server had at this revision.
    async fn reads_operations(&self, revision: u64) -> Value {
        let there = async || self.operations().await["revision"].as_u64() >= Some(revision);
        eventually("revision", there).await;
        self.operations().await
    }

    async fn code_of(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.send(method, path, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}: {answer}");
        assert!(!answer["error"].as_str().unwrap().is_empty());
        answer["code"].clone()
    }
}

fn ids(list: &Value) -> Vec<&str> {
    let list = list.as_array().unwrap().iter();
    list.map(|it| it["id"].as_str().unwrap()).collect()
}

/// The server's time as the page is told it: a little after what the server
/// said, however slow the test is, and nowhere near this computer's.
#[track_caller]
fn is_server_time(now: &Value) {
    let now = now.as_u64().unwrap();
    assert!((NOW..NOW + HOUR).contains(&now), "{now}");
}

#[tokio::test]
async fn what_the_server_lists_reaches_the_page() {
    let mut odd = operation("o2", NOW + HOUR);
    odd["title"] = json!(" Big\u{202e} \u{7}run ");
    odd["place"] = json!("\u{202e}");
    odd["creator"] = json!({"id": "a3", "name": " \u{7}"});
    odd["roles"][0]["name"] = json!("\u{7}");
    odd["secret"] = json!(5);
    odd["mine"] = json!({"answer": "going", "role": "gone", "ship": "Cutlass\n\u{7} Black",
        "reserve": null, "signed_for": NOW});
    odd["description"] = json!(" One\r\n\n  two\u{202e}\tthree\u{2028} ");
    odd["signups"] = json!([{"id": "a3", "name": "Z\u{7}o", "answer": "maybe", "role": null,
        "ship": "\u{7}", "reserve": null}]);
    let past = operation("o3", NOW - 2 * HOUR);
    let fake = Fake::operations(vec![operation("o1", NOW + 2 * HOUR), odd, past]).await;
    let app = App::new("operations-list");
    app.community.start();
    let nothing = json!({"state": "signed_out", "server": null, "me": null, "manage": false,
        "now": null, "revision": null, "upcoming": [], "past": []});
    assert_eq!(app.operations().await, nothing);
    app.sign_in(&fake).await;
    let shown = app.reads_operations(7).await;
    assert_eq!(shown["state"], "ready");
    assert_eq!(shown["epoch"], "e0");
    assert_eq!(shown["me"], "a1");
    assert_eq!(shown["server"], json!(app.community.account()));
    assert_eq!(shown["manage"], true, "the owner may");
    is_server_time(&shown["now"]);
    assert_eq!(ids(&shown["upcoming"]), ["o2", "o1"]);
    assert_eq!(ids(&shown["past"]), ["o3"]);
    let first = &shown["upcoming"][0];
    assert_eq!(first["title"], "Big run");
    assert_eq!(first["place"], Value::Null);
    assert_eq!(first["creator"]["name"], "Unnamed player");
    assert_eq!(first["roles"][0]["name"], "Unnamed role");
    assert_eq!(first["mine"]["ship"], "Cutlass Black");
    assert_eq!(first["mine"]["role"], Value::Null, "gone");
    assert_eq!(first.get("secret"), None);
    assert_eq!(first.get("description"), None);
    eventually("live", async || app.live().await["operations"] == 7).await;

    // Line breaks are all that a description keeps.
    let one = app
        .act("GET", &format!("{OPERATIONS}/o2"), Value::Null)
        .await;
    assert_eq!(one["description"], "One\n\n  twothree");
    assert_eq!(one["signups"][0]["name"], "Zo");
    assert_eq!(one["signups"][0]["ship"], Value::Null);
    assert_eq!(one["epoch"], "e0");
    assert_eq!(one.get("secret"), None);
    is_server_time(&one["now"]);

    // A member needs the permission.
    for (permissions, manage) in [
        (json!(["manage_hauls"]), false),
        (json!(["manage_operations"]), true),
    ] {
        fake.script().account = Some(json!({"id": "a1", "name": "Mira", "role": "member",
            "rank": {"id": "r", "name": "Rank"}, "permissions": permissions}));
        later(&app).await;
        refresh(&app).await;
        assert_eq!(app.operations().await["manage"], manage);
    }

    // Nobody else gets to see it.
    let out = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", out).await;
    assert_eq!(app.operations().await, nothing);
}

#[tokio::test]
async fn an_older_server_is_not_asked_about_operations() {
    let state = r#"{"type":"state","online":[],"visible":true,"party":null,"hauls":1}"#;
    let fake = Fake::live(&format!("{state}\n")).await;
    let app = App::signed_in_live("operations-old", &fake).await;
    eventually("live", async || app.live().await["connected"] == true).await;
    let shown = app.operations_become("unsupported").await;
    assert_eq!(shown["upcoming"], json!([]));
    assert_eq!(app.live().await.get("operations"), None);
    let asked = fake.seen("/v1/operations");
    for _ in 0..10 {
        app.operations_become("unsupported").await;
        sleep(ASK_EVERY / 5).await;
    }
    assert_eq!(fake.seen("/v1/operations"), asked);
    // Until the community updates its server.
    {
        let mut script = fake.script();
        script.operations.known = true;
        script.operations.revision = 1;
        script.operations.operations = vec![operation("o1", NOW + HOUR)];
    }
    fake.tell_of_operations();
    fake.hang_up();
    let shown = app.operations_become("ready").await;
    assert_eq!(ids(&shown["upcoming"]), ["o1"]);
}

#[tokio::test]
async fn a_server_with_neither_stream_nor_operations_is_asked_once() {
    let fake = Fake::start().await;
    let app = App::signed_in_live("operations-older", &fake).await;
    app.operations_become("unsupported").await;
    let started = Instant::now();
    while started.elapsed() < ASK_EVERY * 2 {
        assert_eq!(app.operations().await["state"], "unsupported");
        sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.seen(LIST), 1);
}

#[tokio::test]
async fn the_server_is_asked_only_when_there_is_something_new_and_somebody_looks() {
    let fake = Fake::operations(vec![operation("o1", NOW + HOUR)]).await;
    let app = App::signed_in_live("operations-asks", &fake).await;
    eventually("live", async || app.live().await["operations"] == 7).await;
    // Nobody looks.
    sleep(A_WHILE).await;
    assert_eq!(fake.seen("/v1/operations"), 0);
    app.reads_operations(7).await;
    for _ in 0..50 {
        app.operations().await;
    }
    fake.tell_of_operations();
    sleep(A_WHILE).await;
    assert_eq!(fake.seen(LIST), 1);
    // Something changes, and only then is it asked for, before the page asks.
    fake.change("title", json!("Moved"));
    eventually("again", async || fake.seen(LIST) == 2).await;
    let shown = app.reads_operations(8).await;
    assert_eq!(shown["upcoming"][0]["title"], "Moved");
    sleep(NEWS_EVERY).await;
    assert_eq!(fake.seen(LIST), 2);
    // Also once the connection is back.
    fake.hang_up();
    eventually("back", async || {
        fake.opened() == 2 && fake.open_streams() == 1
    })
    .await;
    eventually("asked", async || {
        app.operations().await;
        fake.seen(LIST) == 3
    })
    .await;
    // And after what the player does, before the server has told of it.
    let path = format!("{OPERATIONS}/o1/signup");
    let opened = fake.opened();
    app.act("DELETE", &path, Value::Null).await;
    eventually("own", async || {
        // Nothing to say, but still there.
        fake.say("{\"type\":\"ping\"}\n");
        fake.seen(LIST) == 4
    })
    .await;
    assert_eq!(fake.opened(), opened, "not for a new connection");
}

#[tokio::test]
async fn without_a_live_connection_the_page_causes_few_requests() {
    let fake = Fake::operations(vec![operation("o1", NOW + HOUR)]).await;
    fake.script().live.known = false;
    let app = App::signed_in_live("operations-few", &fake).await;
    app.reads_operations(7).await;
    let started = Instant::now();
    while started.elapsed() < ASK_EVERY * 2 {
        app.operations().await;
        sleep(Duration::from_millis(10)).await;
    }
    let most = started.elapsed().as_millis() / ASK_EVERY.as_millis() + 2;
    let asked = fake.seen(LIST);
    assert!((2..=most as usize).contains(&asked), "{asked} of {most}");
}

#[tokio::test]
async fn the_last_answer_is_kept_and_nonsense_never_reaches_the_page() {
    let fake = Fake::operations(vec![operation("o1", NOW + HOUR)]).await;
    let app = App::signed_in_live("operations-nonsense", &fake).await;
    let before = app.reads_operations(7).await;
    let list = fake.script().operations.list();
    let broken = |change: &dyn Fn(&mut Value)| {
        let mut list = list.clone();
        change(&mut list);
        Some(list)
    };
    let one =
        |field: &str, value: Value| broken(&|list| list["upcoming"][0][field] = value.clone());
    let twice = list["upcoming"][0].clone();
    let role = twice["roles"][0].clone();
    let says = [
        Some(json!([])),
        broken(&|list| list["epoch"] = json!("")),
        broken(&|list| list["revision"] = json!(-1)),
        broken(&|list| list["past"] = json!([twice])),
        one("id", json!("../me")),
        one("minutes", json!(14)),
        one("minutes", json!(1_441)),
        one("starts_at", json!(u64::MAX)),
        one("changes", Value::Null),
        one("creator", json!({"id": "no id", "name": "x"})),
        one("roles", json!([])),
        one("roles", json!([role, role])),
        one("roles", json!(vec![role.clone(); 13])),
        one(
            "roles",
            json!([{"id": "r1", "name": "x", "places": 101, "going": 0}]),
        ),
        one(
            "roles",
            json!([{"id": "r1", "name": "x", "places": 0, "going": 0}]),
        ),
        one("mine", json!({"answer": "perhaps", "signed_for": 0})),
    ];
    for (number, says) in says.into_iter().enumerate() {
        fake.script().operations.says = says;
        fake.script().operations.revision += 1;
        fake.tell_of_operations();
        let shown = app.operations_become("unreachable").await;
        assert_eq!(shown["upcoming"], before["upcoming"], "{number}");
        fake.script().operations.says = None;
        fake.script().operations.revision += 1;
        fake.tell_of_operations();
        app.operations_become("ready").await;
    }
    // Failures say nothing about the sign-in, and one that wants rest gets it.
    fake.wrong_for(Some((LIST, Fault::Busy(900))));
    fake.script().operations.revision += 1;
    fake.tell_of_operations();
    app.operations_become("unreachable").await;
    let asked = fake.seen(LIST);
    fake.wrong_for(None);
    fake.script().operations.revision += 1;
    fake.tell_of_operations();
    sleep(NEWS_EVERY + A_WHILE).await;
    assert_eq!(app.operations().await["state"], "unreachable");
    assert_eq!(fake.seen(LIST), asked);
    assert_eq!(app.status().await["state"], "signed_in");

    // The same goes for one operation.
    for (field, value) in [
        (
            "signups",
            json!([{"id": "a b", "name": "x", "answer": "no"}]),
        ),
        ("id", json!("o9")),
        ("description", json!(5)),
    ] {
        let mut answer = fake.script().operations.full(&operation("o1", NOW + HOUR));
        answer[field] = value;
        fake.wrong_for(Some((
            ONE,
            Fault::Status(200, Box::leak(answer.to_string().into_boxed_str())),
        )));
        let path = format!("{OPERATIONS}/o1");
        assert_eq!(app.code_of("GET", &path, Value::Null).await, "unreachable");
    }
}

#[tokio::test]
async fn what_the_player_does_is_passed_on_and_shown_at_once() {
    let fake = Fake::operations(vec![operation("o1", NOW + HOUR)]).await;
    let app = App::signed_in_live("operations-changes", &fake).await;
    app.reads_operations(7).await;
    // From here on the list can only change through the answers.
    fake.wrong_for(Some((LIST, Fault::Status(503, ""))));
    let sent = |line: &str, body: Value| (line.to_owned(), body);
    let o1 = format!("{OPERATIONS}/o1");
    let first = async || app.operations().await["upcoming"][0].clone();

    let signup =
        json!({"answer": "going", "role": "r1", "ship": "Cutlass", "starts_at": NOW + HOUR});
    let mut asked = signup.clone();
    asked["location"] = json!("Secret place");
    let answer = app.act("PUT", &format!("{o1}/signup"), asked).await;
    assert_eq!(
        fake.last_sent(),
        sent("PUT /v1/operations/o1/signup", signup)
    );
    assert_eq!(answer["mine"]["role"], "r1");
    assert_eq!(first().await["mine"]["role"], "r1");
    assert_eq!(first().await["changes"], 2);

    let no = json!({"answer": "no", "role": null, "ship": null, "starts_at": NOW + HOUR});
    app.act("PUT", &format!("{o1}/signup"), no.clone()).await;
    assert_eq!(fake.last_sent().1, no);
    app.act("DELETE", &format!("{o1}/signup"), Value::Null)
        .await;
    assert_eq!(fake.last_sent().0, "DELETE /v1/operations/o1/signup");
    assert_eq!(first().await["mine"], Value::Null);
    app.act("DELETE", &format!("{o1}/signups/a2"), Value::Null)
        .await;
    assert_eq!(fake.last_sent().0, "DELETE /v1/operations/o1/signups/a2");

    let draft = json!({"title": "Night run", "description": "Two\nlines", "place": null,
        "starts_at": NOW + 5 * HOUR, "minutes": 90,
        "roles": [{"name": "Crew", "places": 4}]});
    let mut new = draft.clone();
    new["key"] = json!("k1");
    let mut asked = new.clone();
    asked["ship"] = json!("Secret ship");
    asked["roles"][0]["pilot"] = json!("Secret");
    let made = app.act("POST", OPERATIONS, asked).await;
    assert_eq!(fake.last_sent(), sent("POST /v1/operations", new));
    assert_eq!(made["id"], "o2");
    assert_eq!(ids(&app.operations().await["upcoming"]), ["o1", "o2"]);

    let mut edit = draft.clone();
    edit["version"] = json!(1);
    edit["roles"] =
        json!([{"id": "r1", "name": "Crew", "places": null}, {"name": "More", "places": 1}]);
    app.act("PUT", &o1, edit.clone()).await;
    assert_eq!(
        fake.last_sent(),
        sent("PUT /v1/operations/o1", edit.clone())
    );
    assert_eq!(first().await["title"], "Night run");
    let cancel = format!("{o1}/cancel");
    app.act("PUT", &cancel, Value::Null).await;
    assert_eq!(fake.last_sent().0, "PUT /v1/operations/o1/cancel");
    assert_eq!(first().await["cancelled_at"], NOW);

    // Refusals come with their code.
    for (status, code) in [(409, "operation_changed"), (409, "operation_over")] {
        let body = Box::leak(format!(r#"{{"error":"{code}","message":"No."}}"#).into_boxed_str());
        fake.wrong_for(Some(("/o1/cancel", Fault::Status(status, body))));
        assert_eq!(app.code_of("PUT", &cancel, Value::Null).await, code);
    }
    fake.wrong_for(None);

    // What can't be an ID or is too long goes nowhere.
    let seen = fake.seen("/v1/operations/");
    for (method, path) in [
        ("GET", "..%2Fme"),
        ("PUT", "a%20b/cancel"),
        ("DELETE", "o1/signups/..%2F..%2Fme"),
    ] {
        let path = format!("{OPERATIONS}/{path}");
        assert_eq!(app.code_of(method, &path, Value::Null).await, "not_found");
    }
    let mut long = edit;
    long["description"] = json!("x".repeat(64 * 1024));
    assert_eq!(app.code_of("PUT", &o1, long).await, "bad_request");
    assert_eq!(fake.seen("/v1/operations/"), seen);
}

#[tokio::test]
async fn one_that_is_deleted_leaves_the_list_and_the_list_is_asked_for_again() {
    let mut cancelled = operation("o1", NOW + HOUR);
    cancelled["cancelled_at"] = json!(NOW);
    let open = operation("o2", NOW + 2 * HOUR);
    let fake = Fake::operations(vec![cancelled, open]).await;
    let app = App::signed_in_live("operations-deleted", &fake).await;
    app.reads_operations(7).await;
    let path = format!("{OPERATIONS}/o2");
    let code = app.code_of("DELETE", &path, Value::Null).await;
    assert_eq!(code, "operation_open");
    // From here on the list can only change through the answer.
    fake.wrong_for(Some((LIST, Fault::Status(503, ""))));
    eventually("asked", async || {
        fake.say("{\"type\":\"ping\"}\n");
        app.operations().await["state"] == "unreachable"
    })
    .await;
    assert_eq!(ids(&app.operations().await["upcoming"]), ["o1", "o2"]);
    // A new connection ends the wait after that failure.
    fake.wrong_for(None);
    fake.hang_up();
    app.operations_become("ready").await;
    fake.wrong_for(Some((LIST, Fault::Status(503, ""))));
    let (asked, opened) = (fake.seen(LIST), fake.opened());
    let path = format!("{OPERATIONS}/o1");
    let (status, _) = app.send("DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(fake.last_sent().0, "DELETE /v1/operations/o1");
    assert_eq!(ids(&app.operations().await["upcoming"]), ["o2"]);
    eventually("asked again", async || {
        fake.say("{\"type\":\"ping\"}\n");
        fake.seen(LIST) > asked
    })
    .await;
    assert_eq!(fake.opened(), opened, "not for a new connection");
    let gone = app.code_of("DELETE", &path, Value::Null).await;
    assert_eq!(gone, "not_found");
}

#[tokio::test]
async fn one_that_is_gone_leaves_the_list() {
    let fake = Fake::operations(vec![operation("o1", NOW + HOUR)]).await;
    let app = App::signed_in_live("operations-gone", &fake).await;
    app.reads_operations(7).await;
    fake.wrong_for(Some((LIST, Fault::Status(503, ""))));
    fake.script().operations.operations.clear();
    let path = format!("{OPERATIONS}/o1");
    assert_eq!(app.code_of("GET", &path, Value::Null).await, "not_found");
    assert_eq!(app.operations().await["upcoming"], json!([]));
}

#[tokio::test]
async fn an_answer_that_was_overtaken_is_read_again() {
    let mut newer = operation("o1", NOW + HOUR);
    newer["changes"] = json!(5);
    let fake = Fake::operations(vec![newer.clone()]).await;
    let app = App::signed_in_live("operations-overtaken", &fake).await;
    app.reads_operations(7).await;
    // The answer to a change is older than the list.
    let mut older = fake.script().operations.full(&newer);
    older["changes"] = json!(4);
    older["title"] = json!("Before");
    fake.script().operations.says_to_change = Some(older.clone());
    let path = format!("{OPERATIONS}/o1/signup");
    let answer = app.act("DELETE", &path, Value::Null).await;
    assert_eq!(answer["changes"], 5);
    assert_eq!(fake.seen(ONE), 1);
    // Should reading it again fail, the list still keeps what is newer.
    fake.wrong_for(Some((ONE, Fault::Status(503, ""))));
    fake.script().operations.says_to_change = Some(older.clone());
    let answer = app.act("DELETE", &path, Value::Null).await;
    assert_eq!(answer["title"], "Before");
    assert_eq!(app.operations().await["upcoming"][0]["changes"], 5);

    // A server that says no more than that it is done is asked what there is.
    fake.wrong_for(None);
    fake.script().operations.says_to_change = Some(Value::Null);
    let answer = app.act("DELETE", &path, Value::Null).await;
    assert_eq!(answer["changes"], 5);

    // After a restore, the count starts where the backup was.
    {
        let mut script = fake.script();
        script.operations.restores += 1;
        script.operations.operations[0]["changes"] = json!(2);
        script.operations.operations[0]["title"] = json!("Restored");
        script.operations.revision += 1_000;
    }
    let seen = fake.seen(ONE);
    let one = app
        .act("GET", &format!("{OPERATIONS}/o1"), Value::Null)
        .await;
    assert_eq!(one["title"], "Restored");
    assert_eq!(fake.seen(ONE), seen + 1, "not taken for an old one");
    let restored = async || app.operations().await["upcoming"][0]["title"] == "Restored";
    eventually("restored", restored).await;
}

#[tokio::test]
async fn an_older_server_is_not_told_of_the_permission() {
    let state = r#"{"type":"state","online":[],"visible":true,"party":null,"hauls":1}"#;
    let old = Fake::live(&format!("{state}\n")).await;
    let new = Fake::operations(Vec::new()).await;
    let rank = json!({"name": "Scout", "permissions": ["manage_hauls", "manage_operations"]});
    for (fake, name, permissions, knows) in [
        (&old, "operations-rank-old", json!(["manage_hauls"]), false),
        (
            &new,
            "operations-rank-new",
            json!(["manage_hauls", "manage_operations"]),
            true,
        ),
    ] {
        let app = App::signed_in_live(name, fake).await;
        eventually("live", async || app.live().await["connected"] == true).await;
        let made = app.act("POST", "/api/community/ranks", rank.clone()).await;
        assert_eq!(made["asked"]["permissions"], permissions);
        let path = "/api/community/ranks/r1";
        let saved = app.act("PUT", path, rank.clone()).await;
        assert_eq!(saved["asked"]["permissions"], permissions);
        // Nor that it was heard of, so that a server which has since been
        // updated leaves the permission of the rank alone.
        let heard = saved["asked"]["knows"].as_array().unwrap();
        assert_eq!(heard.contains(&json!("manage_operations")), knows);
        assert!(heard.contains(&json!("manage_hauls")));
    }
}

#[tokio::test]
async fn a_report_leaves_out_who_and_what_of_operations() {
    let mut first = operation("o1", NOW + HOUR);
    first["title"] = json!("Jo's big night");
    first["creator"]["name"] = json!("Maker Jo");
    first["signups"] = json!([{"id": "a4", "name": "Signed Zoe", "answer": "maybe",
        "role": null, "ship": null, "reserve": null}]);
    let fake = Fake::operations(vec![first]).await;
    let app = App::signed_in_live("operations-words", &fake).await;
    app.reads_operations(7).await;
    let known = app.community.private_words();
    assert!(known.members.contains(&"Maker Jo".to_owned()));
    assert!(known.titles.contains(&"Jo's big night".to_owned()));
    app.act("GET", &format!("{OPERATIONS}/o1"), Value::Null)
        .await;
    let known = app.community.private_words();
    assert!(known.members.contains(&"Signed Zoe".to_owned()));
}

#[tokio::test]
async fn one_that_ends_moves_to_the_past_without_a_word_from_the_server() {
    // Over a moment after the server's answer.
    let ending = operation("o1", NOW - HOUR + 300);
    let fake = Fake::operations(vec![ending, operation("o2", NOW + HOUR)]).await;
    let app = App::signed_in_live("operations-over", &fake).await;
    app.reads_operations(7).await;
    let over = async || ids(&app.operations().await["past"]) == ["o1"];
    eventually("over", over).await;
    assert_eq!(ids(&app.operations().await["upcoming"]), ["o2"]);
    assert_eq!(fake.seen(LIST), 1);
}
