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
    async fn forget_status(&self) {
        let mut asked = self.community.0.reports.0.lock().await;
        asked.as_mut().unwrap().fresh = Instant::now();
    }
}

#[tokio::test]
async fn a_report_is_sent_once_and_exactly_as_it_was_shown() {
    let (fake, app) = signed_in("reports-whole").await;
    let mut request = wish();
    request["with"] = json!({"from": true});
    let draft = app.act("POST", DRAFT, request).await;
    assert_eq!(
        draft["ways"],
        json!({"community": "Test Org", "public": true})
    );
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
    assert_eq!(app.draft().await["ways"]["community"], Value::Null);
    app.sign_in(&fake).await;
    let asked = fake.seen("GET /v1/status");
    for takes in [None, Some(false)] {
        fake.script().reports.takes = takes;
        *app.community.0.reports.0.lock().await = None;
        let draft = app.draft().await;
        assert_eq!(draft["ways"], json!({"community": null, "public": true}));
        let (status, answer) = app.try_send(&draft).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(answer["code"], "not_offered");
    }
    fake.script().reports.takes = Some(true);
    assert_eq!(app.draft().await["ways"]["community"], Value::Null, "known");
    app.forget_status().await;
    assert_eq!(app.draft().await["ways"]["community"], "Test Org");
    app.draft().await;
    assert_eq!(fake.seen("GET /v1/status"), asked + 3, "not all the time");
    assert_eq!(fake.seen("feedback"), 0);

    // One that is away for a moment still takes them later, but not for ever.
    fake.fault(Some(Fault::Status(500, "")));
    app.forget_status().await;
    assert_eq!(app.draft().await["ways"]["community"], "Test Org");
    app.forget_status().await;
    app.community.0.reports.0.lock().await.as_mut().unwrap().yes = Some(Instant::now());
    assert_eq!(app.draft().await["ways"]["community"], Value::Null);
}

#[tokio::test]
async fn a_strange_server_can_not_hold_up_a_report() {
    let (fake, app) = signed_in("reports-strange").await;
    for fault in [
        Fault::Silent,
        Fault::Endless,
        Fault::Huge,
        Fault::Redirect("http://127.0.0.1:9".into()),
        Fault::Status(200, "[]"),
        Fault::Status(200, r#"{"feedback": "yes"}"#),
    ] {
        fake.fault(Some(fault));
        *app.community.0.reports.0.lock().await = None;
        assert_eq!(app.draft().await["ways"]["community"], Value::Null);
    }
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
    assert_eq!(app.draft().await["ways"]["community"], Value::Null);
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
    assert_eq!(draft["ways"]["community"], "your community");
    assert_eq!(draft["report"]["app"]["device"], "phone");
    assert_eq!(
        draft["report"]["errors"],
        json!([{"at": 5, "text": "[name] of [community] at [address]"}])
    );
    fake.fault(Some(Fault::Status(500, "")));
    let body = json!({"id": draft["report"]["id"], "screenshot": null});
    let (status, refused) = ask(&phone, "POST", SEND, body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    for text in [&text, &refused] {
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
