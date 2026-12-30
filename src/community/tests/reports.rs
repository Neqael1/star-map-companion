//! Reports on their way to the community server.
use super::*;

const DRAFT: &str = "/api/feedback/draft";
const SEND: &str = "/api/feedback/send";
/// The start of a JPEG picture.
const PICTURE: &str = "/9j/4AAQSkZJRgAB";

#[derive(Default)]
pub struct Script {
    /// What the status says about reports, if anything.
    pub takes: Option<bool>,
    /// Said to the next reports instead of accepting them.
    refusals: Vec<Response>,
    reports: Vec<Value>,
}

impl Script {
    pub fn answer(&mut self, line: &str, body: &Value) -> Option<Response> {
        if line != "POST /v1/feedback" {
            return None;
        }
        if !self.refusals.is_empty() {
            return Some(self.refusals.remove(0));
        }
        let is_new = !self.reports.contains(body);
        self.reports.push(body.clone());
        let status = if is_new { 201 } else { 200 };
        Some(json_answer(status, json!({"id": body["report"]["id"]})))
    }
}

fn wish() -> Value {
    json!({"kind": "other", "what": "It stopped"})
}

async fn signed_in(name: &str) -> (Fake, App) {
    let fake = Fake::start().await;
    fake.script().reports.takes = Some(true);
    let app = App::new(name);
    app.sign_in(&fake).await;
    (fake, app)
}

impl App {
    async fn draft(&self) -> Value {
        self.act("POST", DRAFT, wish()).await
    }

    async fn try_send(&self, draft: &Value) -> (StatusCode, Value) {
        let id = &draft["report"]["id"];
        self.send("POST", SEND, json!({"id": id, "screenshot": null}))
            .await
    }

    /// Whatever is known of the server is old by now.
    fn forget_status(&self) {
        self.community.0.reports.asked().fresh = None;
    }

    /// The ways to send a report that is made now.
    async fn ways(&self) -> Value {
        self.draft().await["ways"].take()
    }

    /// Make reports until their state is this, as a slow computer may need more
    /// than one for an answer.
    async fn draft_that(&self, state: &str) -> Value {
        for _ in 0..200 {
            let draft = self.draft().await;
            if draft["ways"]["state"] == state {
                return draft;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("never {state}");
    }
}

fn takes() -> Value {
    json!({"community": "Test Org", "state": "takes", "public": true})
}

fn unknown() -> Value {
    json!({"community": "Test Org", "state": "unknown", "public": true})
}

fn none() -> Value {
    json!({"community": null, "state": "none", "public": true})
}

#[tokio::test]
async fn a_report_is_sent_once_and_exactly_as_it_was_shown() {
    let (fake, app) = signed_in("reports-whole").await;
    let mut request = wish();
    request["with"] = json!({"from": true});
    let draft = app.act("POST", DRAFT, request).await;
    assert_eq!(draft["ways"], takes());
    assert_eq!(draft["report"]["from"], "Mira");
    assert_eq!(fake.seen("feedback"), 0, "nothing is sent by itself");

    let picture = json!({"type": "image/jpeg", "data": PICTURE});
    let body = json!({"id": draft["report"]["id"], "screenshot": picture});
    // Clicked twice.
    let (first, second) = tokio::join!(
        app.act("POST", SEND, body.clone()),
        app.act("POST", SEND, body.clone())
    );
    assert_eq!(
        (first, second),
        (json!({"sent": true}), json!({"sent": true}))
    );
    let reports = fake.script().reports.reports.clone();
    assert_eq!(
        reports,
        [json!({"report": draft["report"], "screenshot": picture})]
    );
    // Without a tick there is no name.
    assert_eq!(app.draft().await["report"]["from"], Value::Null);
}

#[tokio::test]
async fn a_community_is_only_offered_if_its_server_takes_reports() {
    let fake = Fake::start().await;
    let app = App::new("reports-offer");
    assert_eq!(app.ways().await, none(), "in no community");
    app.sign_in(&fake).await;
    let asked = fake.seen("GET /v1/status");
    for takes in [None, Some(false)] {
        fake.script().reports.takes = takes;
        app.forget_status();
        let draft = app.draft().await;
        assert_eq!(draft["ways"], none());
        let (status, answer) = app.try_send(&draft).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(answer["code"], "not_offered");
    }
    fake.script().reports.takes = Some(true);
    assert_eq!(app.ways().await, none(), "known");
    app.forget_status();
    assert_eq!(app.ways().await, takes());
    app.draft().await;
    assert_eq!(fake.seen("GET /v1/status"), asked + 3, "not all the time");
    assert_eq!(fake.seen("feedback"), 0);

    // One that is away for a moment still takes them later, but who knows for
    // how long.
    fake.fault(Some(Fault::Status(500, "")));
    app.forget_status();
    assert_eq!(app.ways().await, takes());
    app.forget_status();
    app.community.0.reports.asked().lasts = Some(Instant::now());
    assert_eq!(app.ways().await, unknown());

    fake.fault(None);
    app.draft_that("takes").await;
    let out = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", out).await;
    assert_eq!(app.ways().await, none(), "signed out");
}

#[tokio::test]
async fn a_strange_answer_is_no_answer() {
    let (fake, app) = signed_in("reports-strange").await;
    for fault in [
        Fault::Silent,
        Fault::Endless,
        Fault::Huge,
        Fault::Redirect("http://127.0.0.1:9".into()),
        Fault::Status(500, ""),
        Fault::Status(404, r#"{"error": "not_found", "message": "x"}"#),
        Fault::Status(200, "<html>Sign in to this network</html>"),
        Fault::Status(200, "[]"),
        Fault::Status(200, "{}"),
        Fault::Status(200, r#"{"feedback": true}"#),
        Fault::Status(200, r#"{"api": {"min": 1, "max": 1}, "feedback": "yes"}"#),
    ] {
        fake.fault(Some(fault));
        let asked = fake.seen("GET /v1/status");
        assert_eq!(app.ways().await, unknown());
        // It may still be waiting for one that says nothing.
        let is_done = async || !app.community.0.reports.asked().is_asking;
        super::live::eventually("asked", is_done).await;
        assert_eq!(fake.seen("GET /v1/status"), asked + 1, "with each report");
    }
}

#[tokio::test]
async fn a_report_does_not_wait_for_a_question_that_is_under_way() {
    let (fake, app) = signed_in("reports-under-way").await;
    let hold = Arc::new(Notify::new());
    fake.script().hold = Some(hold.clone());
    let asked = fake.seen("GET /v1/status");
    let second = async {
        let is_asking = async || fake.seen("GET /v1/status") > asked;
        super::live::eventually("asking", is_asking).await;
        // A slow computer may have given up on the first by now, but then this
        // one doesn't get an answer either.
        assert_eq!(app.ways().await, unknown());
        fake.script().hold = None;
        hold.notify_waiters();
        hold.notify_one();
    };
    tokio::join!(app.draft(), second);
    assert_eq!(app.draft_that("takes").await["ways"], takes());
}

#[tokio::test]
async fn only_the_first_of_many_reports_waits_long() {
    let app = App::new("reports-waits");
    let address = |link: &str| Address::parse(link).unwrap().0;
    let (one, other) = (
        address("https://one.testing"),
        address("https://other.testing"),
    );
    let ask = |address: &Address| app.community.may_ask(address, false);
    let answer = |takes: Option<bool>| {
        let mut asked = app.community.0.reports.asked();
        asked.is_asking = false;
        asked.learn(takes);
    };
    let (long, short) = (Duration::from_secs(3), Duration::from_millis(500));
    assert_eq!(app.community.may_ask(&one, true), None, "left alone");
    assert_eq!(ask(&one), Some(long));
    assert_eq!(ask(&one), None, "under way");
    for _ in 0..3 {
        answer(None);
        assert_eq!(ask(&one), Some(short), "at once, but not for long");
    }
    answer(Some(true));
    assert_eq!(ask(&one), None, "known");
    app.forget_status();
    assert_eq!(ask(&one), Some(long));
    answer(None);
    assert_eq!(ask(&one), None, "it said yes not long ago");
    // Nothing of this says anything about another server.
    assert_eq!(ask(&other), Some(long));
}

#[tokio::test]
async fn a_report_made_while_nobody_answered_is_sent_once_the_server_is_back() {
    let (fake, app) = signed_in("reports-back").await;
    fake.fault(Some(Fault::Status(500, "")));
    let first = app.draft().await;
    let second = app.draft().await;
    assert_eq!((&first["ways"], &second["ways"]), (&unknown(), &unknown()));
    for _ in 0..2 {
        let (status, answer) = app.try_send(&first).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(answer["code"], "unreachable");
    }
    assert_eq!(fake.seen("feedback"), 0, "asked first");

    fake.fault(None);
    assert_eq!(app.try_send(&first).await.1, json!({"sent": true}));
    assert_eq!(fake.script().reports.reports[0]["report"], first["report"]);
    assert_eq!(app.ways().await, takes(), "that was an answer too");

    fake.script().reports.takes = None;
    let (status, answer) = app.try_send(&second).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["code"], "not_offered");
    assert_eq!(app.ways().await, none());
    assert_eq!(fake.seen("feedback"), 1);
}

#[tokio::test]
async fn a_player_is_signed_in_before_the_keyring_and_the_server_have_answered() {
    let (fake, mut app) = signed_in("reports-start").await;
    // Nothing has been read from the keyring yet.
    app.restart();
    assert!(app.community.current_key().is_none());
    let draft = app.draft_that("takes").await;
    assert_eq!(draft["ways"], takes());
    app.restart();
    fake.fault(Some(Fault::Status(500, "")));
    assert_eq!(app.ways().await, unknown());

    // The server doesn't answer who this is either.
    app.community.start();
    app.until("unreachable").await;
    let away = app.draft().await;
    assert_eq!(away["ways"], unknown());
    fake.fault(None);
    for draft in [away, app.draft_that("takes").await] {
        assert_eq!(app.try_send(&draft).await.1, json!({"sent": true}));
    }

    // Without the key the player is signed out in the end.
    app.keyring.broken.store(true, Ordering::SeqCst);
    app.restart();
    app.community.start();
    app.until("signed_out").await;
    assert_eq!(app.ways().await, none());
}

#[tokio::test]
async fn a_report_that_could_not_be_sent_is_still_there() {
    let (fake, app) = signed_in("reports-refused").await;
    let draft = app.draft().await;
    let busy = |seconds: u64| {
        let body = Json(json!({"error": "rate_limited", "message": "x"}));
        let wait = [(header::RETRY_AFTER, seconds.to_string())];
        (StatusCode::TOO_MANY_REQUESTS, wait, body).into_response()
    };
    let refuse = |status: u16, code: &str| {
        json_answer(status, json!({"error": code, "message": "their own words"}))
    };
    for (refusal, code, message) in [
        (busy(5), "rate_limited", "in a moment"),
        (busy(9_999), "rate_limited", "tomorrow"),
        (
            refuse(503, "feedback_unavailable"),
            "feedback_unavailable",
            "right now",
        ),
        (refuse(408, "too_slow"), "too_slow", "without the picture"),
        (refuse(503, "other"), "unreachable", "Could not reach"),
        (
            refuse(500, "feedback_unavailable"),
            "unreachable",
            "Could not reach",
        ),
        (refuse(400, "bad_report"), "bad_report", "didn't accept"),
        (refuse(400, "<script>"), "unreachable", "Could not reach"),
        (
            json_answer(201, json!({"id": "another"})),
            "unreachable",
            "Could not reach",
        ),
        (
            json_answer(200, json!([])),
            "unreachable",
            "Could not reach",
        ),
        (refuse(404, "not_found"), "not_found", "any more"),
    ] {
        fake.script().reports.refusals.push(refusal);
        let (status, answer) = app.try_send(&draft).await;
        let is_gone = code == "not_found";
        assert_eq!(status == StatusCode::NOT_FOUND, is_gone, "{answer}");
        assert_eq!(answer["code"], code, "{answer}");
        let text = answer["error"].as_str().unwrap();
        assert!(text.contains(message), "{text}");
        assert!(
            !text.contains("127.0.0.1") && !text.contains("their"),
            "{text}"
        );
        assert_eq!(app.status().await["state"], "signed_in", "{code}");
    }
    assert_eq!(app.ways().await, none());
    assert_eq!(app.try_send(&draft).await.1, json!({"sent": true}));
    let report = &fake.script().reports.reports[0]["report"];
    assert_eq!(*report, draft["report"]);
}

#[tokio::test]
async fn a_report_may_take_longer_than_other_requests() {
    let (fake, app) = signed_in("reports-slow").await;
    let draft = app.draft().await;
    let hold = Arc::new(Notify::new());
    fake.script().hold = Some(hold.clone());
    let release = async {
        // Longer than this companion waits for anything else.
        sleep(app.community.0.patience + Duration::from_millis(200)).await;
        hold.notify_one();
    };
    let ((_, answer), ()) = tokio::join!(app.try_send(&draft), release);
    assert_eq!(answer, json!({"sent": true}));
}

#[tokio::test]
async fn a_report_never_goes_to_another_community_or_account() {
    let (fake, app) = signed_in("reports-other").await;
    let draft = app.draft().await;
    app.act(
        "POST",
        "/api/community/sign-out",
        json!({"everywhere": false}),
    )
    .await;
    assert_eq!(app.try_send(&draft).await.1["code"], "signed_out");
    fake.script().account = Some(json!({"id": "a7", "name": "Bo", "role": "member"}));
    app.sign_in(&fake).await;
    assert_eq!(app.try_send(&draft).await.1["code"], "other_community");
    assert_eq!(fake.seen("feedback"), 0);
    // A sign-in that has ended on the server is noticed.
    let draft = app.draft().await;
    fake.script().tokens.clear();
    assert_eq!(app.try_send(&draft).await.1["code"], "signed_out");
    assert_eq!(app.status().await["state"], "signed_out");
}

#[tokio::test]
async fn a_paired_device_learns_nothing_about_the_community() {
    let (fake, app) = signed_in("reports-phone").await;
    let (phone, desktop) = phone_and_desktop(&app.community);
    let host = fake.address.strip_prefix("http://").unwrap().to_owned();
    let ask = async |router: &Router, method: &str, path: &str, body: Value| {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, HOST)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()));
        let answer = router.clone().oneshot(request.unwrap()).await.unwrap();
        let status = answer.status();
        let body = answer.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    };
    let mut request = wish();
    request["errors"] = json!([{"at": 5, "text": format!("Mira of Test Org at {host}")}]);
    request["with"] = json!({"errors": true});
    let (_, text) = ask(&phone, "POST", DRAFT, request).await;
    let draft: Value = serde_json::from_str(&text).unwrap();
    let yours =
        |state: &str| json!({"community": "your community", "state": state, "public": true});
    assert_eq!(draft["ways"], yours("takes"));
    assert_eq!(draft["report"]["app"]["device"], "phone");
    assert_eq!(
        draft["report"]["errors"],
        json!([{"at": 5, "text": "[name] of [community] at [address]"}])
    );
    fake.fault(Some(Fault::Status(500, "")));
    let body = json!({"id": draft["report"]["id"], "screenshot": null});
    let (status, refused) = ask(&phone, "POST", SEND, body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    app.forget_status();
    app.community.0.reports.asked().lasts = None;
    let (_, away) = ask(&phone, "POST", DRAFT, wish()).await;
    let answer: Value = serde_json::from_str(&away).unwrap();
    assert_eq!(answer["ways"], yours("unknown"));
    for text in [&text, &refused, &away] {
        assert!(!text.contains("Test Org") && !text.contains(&host) && !text.contains("Mira"));
    }
    fake.fault(None);

    // Neither side can read or send what the other has made.
    let file = format!(
        "/api/feedback/{}/file",
        draft["report"]["id"].as_str().unwrap()
    );
    let public = file.replace("/file", "/public");
    assert_eq!(
        ask(&phone, "GET", &file, Value::Null).await.0,
        StatusCode::OK
    );
    for (method, path, body) in [
        ("GET", &*file, Value::Null),
        ("GET", &*public, Value::Null),
        ("POST", SEND, body.clone()),
    ] {
        let (status, text) = ask(&desktop, method, path, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(text.contains("draft_gone"));
    }
    assert_eq!(ask(&phone, "POST", SEND, body).await.0, StatusCode::OK);
}

#[tokio::test]
async fn an_address_stays_out_of_reports_from_when_it_is_first_tried() {
    let app = App::new("reports-tried");
    let try_it = async |link: &str| {
        let body = json!({"link": link});
        app.refused("POST", "/api/community/sign-in", body).await
    };
    // None of them is a community, and one isn't even a link that works.
    let (error, ..) = tokio::join!(
        try_it("https://stars.wolves.test/invite/ABCDEFGHJKMN"),
        try_it("wolves.family:8443"),
        try_it("https://den.wolfpack.gaming"),
        try_it("http://pack.wolves.party/"),
    );
    let mut request = wish();
    request["what"] = json!(
        "I tried stars.wolves.test, HTTPS://Wolves.Family:8443/x, wolves.family, den.wolfpack.gaming and pack.wolves.party"
    );
    request["errors"] = json!([{"at": 1, "text": error},
        {"at": 2, "text": "The community server at wolves.family:8443 has a problem"}]);
    request["plan"] = json!({"missions": [{"id": "m1", "title": "For wolves.family",
        "pickups": [], "deliveries": []}]});
    request["with"] = json!({"errors": true, "plan": true});
    let check = async || {
        let draft = app.act("POST", DRAFT, request.clone()).await;
        let id = draft["report"]["id"].as_str().unwrap();
        let path = format!("/api/feedback/{id}/public");
        let public = app.act("GET", &path, Value::Null).await;
        for text in [draft.to_string(), public.to_string()] {
            let text = text.to_lowercase();
            for word in ["wolves", "wolfpack", "8443"] {
                assert!(!text.contains(word), "{word} in {text}");
            }
        }
    };
    check().await;
    app.act("DELETE", "/api/community", Value::Null).await;
    check().await;
    // Another community changes nothing about that.
    let fake = Fake::start().await;
    app.sign_in(&fake).await;
    check().await;
}

#[tokio::test]
async fn a_picture_that_is_too_big_for_a_proxy_says_so() {
    let (fake, app) = signed_in("reports-proxy").await;
    let draft = app.draft().await;
    let page = || {
        let page = "<html><h1>413 Request Entity Too Large</h1><hr>nginx</html>";
        (StatusCode::PAYLOAD_TOO_LARGE, page).into_response()
    };
    fake.script().reports.refusals = vec![page(), page()];
    let picture = json!({"type": "image/jpeg", "data": PICTURE});
    let body = json!({"id": draft["report"]["id"], "screenshot": picture});
    let (status, answer) = app.send("POST", SEND, body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(answer["code"], "too_large");
    let text = answer["error"].as_str().unwrap();
    assert!(text.contains("without the picture"), "{text}");
    let (_, answer) = app.try_send(&draft).await;
    assert_eq!(answer["code"], "too_large");
    let text = answer["error"].as_str().unwrap();
    assert!(!text.contains("picture"), "there is none: {text}");
    assert_eq!(app.status().await["state"], "signed_in");
    assert_eq!(app.try_send(&draft).await.1, json!({"sent": true}));
}

/// Answers a report as nginx does with its usual limit: as soon as it knows how
/// long the request is, while the rest is still on its way.
async fn behind_a_proxy(fake: &Fake) -> Fake {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, copy, copy_bidirectional, sink};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let server = fake.address.trim_start_matches("http://").to_owned();
    tokio::spawn(async move {
        while let Ok((mut app, _)) = listener.accept().await {
            let server = server.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.windows(4).any(|it| it == b"\r\n\r\n") {
                    head.push(app.read_u8().await?);
                }
                if head.starts_with(b"POST /v1/feedback") {
                    let page = "<html><h1>413 Request Entity Too Large</h1></html>";
                    let length = page.len();
                    let answer = format!(
                        "HTTP/1.1 413 Request Entity Too Large\r\nContent-Type: text/html\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{page}"
                    );
                    app.write_all(answer.as_bytes()).await?;
                    app.shutdown().await?;
                    return copy(&mut app, &mut sink()).await.map(drop);
                }
                let mut server = tokio::net::TcpStream::connect(server).await?;
                server.write_all(&head).await?;
                copy_bidirectional(&mut app, &mut server).await.map(drop)
            });
        }
    });
    Fake {
        address,
        script: fake.script.clone(),
    }
}

#[tokio::test]
async fn a_proxy_may_refuse_a_picture_before_it_has_arrived() {
    let fake = Fake::start().await;
    fake.script().reports.takes = Some(true);
    let front = behind_a_proxy(&fake).await;
    let app = App::new("reports-front");
    app.sign_in(&front).await;
    let draft = app.draft().await;
    let data = format!("/9j/{}", "A".repeat(1_200_000));
    let picture = json!({"type": "image/jpeg", "data": data});
    let body = json!({"id": draft["report"]["id"], "screenshot": picture});
    let (_, answer) = app.send("POST", SEND, body).await;
    assert_eq!(answer["code"], "too_large", "{answer}");
    let text = answer["error"].as_str().unwrap();
    assert!(text.contains("without the picture"), "{text}");
}

#[tokio::test]
async fn a_community_that_was_left_is_named_in_no_report() {
    let (_fake, app) = signed_in("reports-left").await;
    let name = app.status().await["server"]["name"].clone();
    let name = name.as_str().unwrap();
    app.act(
        "POST",
        "/api/community/sign-out",
        json!({"everywhere": false}),
    )
    .await;
    app.act("DELETE", "/api/community", Value::Null).await;
    let mut request = wish();
    request["with"] = json!({"errors": true});
    request["errors"] = json!([{"at": 1, "text": format!("Signed out of {name}")}]);
    let draft = app.act("POST", DRAFT, request).await;
    let text = &draft["report"]["errors"][0]["text"];
    assert_eq!(text, "Signed out of [community]");
}
