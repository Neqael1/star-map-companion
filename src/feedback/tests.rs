use axum::{
    body::Body,
    http::{Request as HttpRequest, request::Builder},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

use super::*;
use crate::{MobileShare, PhoneSharing, Services, TelemetryService, board::Board, update::Updater};

const HOST: &str = "127.0.0.1:4173";
const DRAFT: &str = "/api/feedback/draft";
const SEND: &str = "/api/feedback/send";
const CONTRACT: &str = "11111111-2222-4333-8444-555555555555";

/// A contract with a pickup at a known place and an unknown delivery.
fn log() -> String {
    let marker = |objective: &str, position: &str| {
        format!(
            "<2026-01-02T03:04:05.678Z> [Notice] <CLocalMissionPhaseMarker::CreateMarker> Creating objective marker: missionId [{CONTRACT}], generator name [Some_Hauling], contract [HaulCargo_AToB], contractDefinitionId[AAAA-1], objectiveId [{objective}], markerEntityId [9], zoneHostId [990000000001], position [{position}] [Missions]"
        )
    };
    [
        "<2026-01-02T03:04:04.678Z> [Notice] <X> Player[Test_Pilot] PlayerId[200000000001]".into(),
        format!("<2026-01-02T03:04:05.678Z> [Notice] <SHUDEvent_OnNotification> Added notification \"Contract Accepted: Small Haul: \" [7] to queue. New queue size: 1, MissionId: [{CONTRACT}], ObjectiveId: [] [Missions]"),
        marker("pickup_a_0", "x: -747409.136837, y: -116733.519176, z: -262094.438106"),
        marker("dropoff_a_0", "x: 1.5, y: 2.5, z: 3.5"),
    ]
    .join("\n")
}

struct Rig {
    desktop: Router,
    phone: Router,
}

impl Rig {
    fn new() -> Self {
        Self::reading(|| {
            Some(Recent {
                start: String::new(),
                text: log(),
            })
        })
    }

    fn reading(log: impl Fn() -> Option<Recent> + Send + Sync + 'static) -> Self {
        let catalog = Arc::new(Catalog::load().unwrap());
        let telemetry = TelemetryService::disconnected();
        let plan = SharedPlan::load(None);
        let community = Community::none();
        let feedback = Feedback::with(catalog.clone(), &plan, &community, log);
        let board = Board::new(&telemetry, &community);
        let phone = crate::mobile_app(catalog.clone(), telemetry.clone(), &plan, &board, &feedback);
        let sharing = PhoneSharing {
            share: MobileShare::default(),
            mobile_app: phone.clone(),
            port: 4173,
        };
        let services = Services {
            shared_plan: &plan,
            board: &board,
            updater: &Updater::new(),
            community: &community,
            feedback: &feedback,
        };
        let desktop = crate::desktop_app(HOST.into(), catalog, telemetry, sharing, &services);
        Self { desktop, phone }
    }

    async fn ask(&self, request: Builder, body: impl Into<Body>) -> Response {
        let request = request
            .header(header::HOST, HOST)
            .body(body.into())
            .unwrap();
        self.desktop.clone().oneshot(request).await.unwrap()
    }

    async fn post(&self, path: &str, body: &Value) -> (StatusCode, Value) {
        let request = HttpRequest::post(path).header(header::CONTENT_TYPE, "application/json");
        read(self.ask(request, body.to_string()).await).await
    }

    async fn draft(&self, body: Value) -> Value {
        let (status, mut answer) = self.post(DRAFT, &body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["report"].take()
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        read(self.ask(HttpRequest::get(path), Body::empty()).await).await
    }
}

async fn read(answer: Response) -> (StatusCode, Value) {
    let status = answer.status();
    let body = answer.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn a_report_has_what_was_asked_for_and_nothing_else() {
    let rig = Rig::new();
    let request = json!({
        "kind": "mission", "what": " It has the wrong station.\r\nTwice\u{202e} \u{7} ",
        "expected": "", "screen": "Missions <b>", "ship": "AEGS_Avenger_Titan",
        "browser": "Firefox 140\n", "device": "phone", "mission": "m1",
        "errors": [{"at": 1.5, "text": "At C:\\Users\\Jane\\x.log: gone"}, {"at": "x"}, null, 7],
        "plan": {"start": "everus", "chosenStart": "everus", "ship": "avenger-titan",
            "chosenShip": "avenger-titan", "earnings": [1], "missions": [{"id": "m1", "title": "Small Haul",
            "reward": 5, "pickups": [], "deliveries": [], "log": {"id": CONTRACT}}]},
        "with": {"plan": true, "log": true, "errors": true, "from": true},
    });
    let mut report = rig.draft(request.clone()).await;
    let lines = report["log"]["lines"].take();
    let lines = lines.as_array().unwrap();
    assert_eq!(lines.len(), 3, "{lines:#?}");
    let id = report["id"].take();
    let id = id.as_str().unwrap();
    assert_eq!(id.len(), 43);
    assert!(
        id.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    let mission = json!({"id": "m1", "title": "Small Haul", "pickups": [], "deliveries": [],
        "log": {"id": CONTRACT}});
    assert_eq!(
        report,
        json!({
            "format": 1, "id": null, "kind": "mission", "what": "It has the wrong station.\nTwice",
            "expected": null,
            "app": {"version": env!("CARGO_PKG_VERSION"), "system": SYSTEM, "device": "computer",
                "browser": "Firefox 140"},
            "screen": "Missions b", "ship": "Aegis Avenger Titan",
            "fingerprint": "mission/aaaa-1/delivery-1-unknown",
            "mission": mission,
            "plan": {"start": "everus", "end": "", "ship": "avenger-titan", "missions": [mission],
                "splits": {}, "pins": {}},
            "errors": [{"at": 1, "text": "At [path]: gone"}],
            "log": {"contract": CONTRACT, "lines": null}, "from": null,
        })
    );

    let mut request = request;
    request["with"] = json!({});
    let report = rig.draft(request).await;
    assert_eq!(report["plan"], Value::Null);
    assert_eq!(report["log"], Value::Null);
    assert_eq!(report["errors"], json!([]));
    assert_ne!(report["id"], id);
}

#[tokio::test]
async fn a_report_can_be_about_a_contract_that_is_not_in_the_plan() {
    let rig = Rig::new();
    let ask = |kind: &str, mission: &str| {
        json!({"kind": kind, "what": "x", "mission": mission,
        "with": {"log": true}})
    };
    let report = rig.draft(ask("cargo", CONTRACT)).await;
    assert_eq!(report["mission"], Value::Null);
    assert_eq!(report["fingerprint"], "cargo/aaaa-1/delivery-1-unknown");
    assert_eq!(report["log"]["contract"], CONTRACT);
    for unknown in ["", "nobody", "Test_Pilot", "2", "é"] {
        let report = rig.draft(ask("idea", unknown)).await;
        assert_eq!(
            (&report["log"], &report["fingerprint"]),
            (&Value::Null, &Value::Null)
        );
    }
    // Without a log there is still a report.
    let rig = Rig::reading(|| None);
    let report = rig.draft(ask("mission", CONTRACT)).await;
    assert_eq!(
        (&report["log"], &report["fingerprint"]),
        (&Value::Null, &Value::Null)
    );
}

/// Whether telemetry may go to others decides whether it is in a report. What is
/// shown is what is saved, and what a public report is made from.
#[tokio::test]
async fn telemetry_is_only_in_a_report_if_it_may_be_shared() {
    let rig = Rig::new();
    let stop = |place: &str| json!({"location": place, "completed": false});
    let telemetry = json!({"key": "k", "title": "Secret run", "definition": "SECRET-1",
        "objective": "Take 3/8 SCU to Lorville", "completed": 3, "total": 8});
    let request = json!({
        "kind": "mission", "what": "x", "ship": "Aegis Avenger Titan", "mission": "m1",
        "plan": {"start": "lorville", "ship": "avenger-titan", "missions": [
            {"id": "m1", "title": "Secret run", "pickups": [], "deliveries": [stop("lorville")],
                "telemetry": telemetry},
            {"id": "m2", "title": "Small Haul", "pickups": [stop("area18")],
                "deliveries": [stop("lorville")], "log": {"id": CONTRACT},
                "telemetry": {"key": "l", "title": "Small Haul", "objective": "to Lorville"}},
        ]},
        "with": {"plan": true, "log": true},
    });
    let (_, answer) = rig.post(DRAFT, &request).await;
    let report = &answer["report"];
    let id = report["id"].as_str().unwrap();
    let (_, file) = rig.get(&format!("/api/feedback/{id}/file")).await;
    assert_eq!(file, *report);
    let (_, public) = rig.get(&format!("/api/feedback/{id}/public")).await;
    let public = decoded(public["url"].as_str().unwrap());
    assert_eq!(public.contains("Titan"), SHARED_TELEMETRY);
    let all = (report.to_string() + &public).to_lowercase();
    for word in ["secret", "lorville", "titan", "telemetry"] {
        assert_eq!(all.contains(word), SHARED_TELEMETRY, "{word}: {all}");
    }
    let left_out = answer["left_out"].as_array().unwrap();
    assert_eq!(left_out.len(), usize::from(!SHARED_TELEMETRY));
    // The log has this one as well: its title, and where the pickup is.
    let logged = &report["plan"]["missions"][1];
    assert_eq!(logged["title"], "Small Haul");
    assert_eq!(logged["pickups"][0]["location"], "area18");
    let fingerprint = if SHARED_TELEMETRY {
        json!("mission/secret-1/not-in-log")
    } else {
        Value::Null
    };
    assert_eq!(report["fingerprint"], fingerprint);

    // The ship can't be told from telemetry without the plan it was chosen in.
    let mut request = request;
    request["plan"]["chosenShip"] = json!("hammerhead");
    let report = rig.draft(request.clone()).await;
    assert_eq!(report["ship"].is_string(), SHARED_TELEMETRY);
    request["plan"]["chosenShip"] = json!("avenger-titan");
    let report = rig.draft(request).await;
    assert_eq!(report["ship"], "Aegis Avenger Titan");
}

#[tokio::test]
async fn texts_have_limits_and_say_so() {
    let rig = Rig::new();
    let ask = |what: String, expected: String| {
        json!({"kind": "idea", "what": what,
        "expected": expected})
    };
    let longest = "🚀".repeat(WHAT / 2);
    let report = rig.draft(ask(longest.clone(), "é".repeat(EXPECTED))).await;
    assert_eq!(report["what"], longest);
    for (body, code) in [
        (ask(" \n\u{200e}".into(), String::new()), "empty"),
        (ask(longest + "x", String::new()), "too_long"),
        (ask("x".into(), "é".repeat(EXPECTED + 1)), "too_long"),
        (json!({"kind": "sale", "what": "x"}), "bad_request"),
        (json!({"kind": "idea"}), "bad_request"),
        (json!([]), "bad_request"),
    ] {
        let (status, answer) = rig.post(DRAFT, &body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(answer["code"], code);
        assert!(answer["error"].as_str().unwrap().len() > 10);
    }
    let request = HttpRequest::post(DRAFT).header(header::CONTENT_TYPE, "application/json");
    let (status, answer) = read(rig.ask(request, "{").await).await;
    assert_eq!(
        (status, &answer["code"]),
        (StatusCode::BAD_REQUEST, &json!("bad_request"))
    );
    let body = json!({"kind": "idea", "what": "x".repeat(DRAFT_LIMIT)});
    let (status, answer) = rig.post(DRAFT, &body).await;
    assert_eq!(
        (status, &answer["code"]),
        (StatusCode::PAYLOAD_TOO_LARGE, &json!("too_large"))
    );
}

#[tokio::test]
async fn only_the_last_errors_are_kept_and_cut() {
    let rig = Rig::new();
    let errors: Vec<_> = (0..90)
        .map(|at| json!({"at": at, "text": format!("{at} {}", "é ".repeat(3_000))}))
        .collect();
    let body = json!({"kind": "other", "what": "x", "errors": errors, "with": {"errors": true}});
    let report = rig.draft(body).await;
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), ERRORS);
    assert_eq!(errors[0]["at"], 70);
    assert!(
        errors
            .iter()
            .all(|it| length(it["text"].as_str().unwrap()) <= ERROR)
    );
}

#[tokio::test]
async fn only_the_last_few_reports_are_kept() {
    let rig = Rig::new();
    let mut ids = Vec::new();
    for _ in 0..=KEPT {
        let report = rig.draft(json!({"kind": "idea", "what": "x"})).await;
        ids.push(report["id"].as_str().unwrap().to_owned());
    }
    let file = |id: &str| format!("/api/feedback/{id}/file");
    let (status, answer) = rig.get(&file(&ids[0])).await;
    assert_eq!(
        (status, &answer["code"]),
        (StatusCode::NOT_FOUND, &json!("draft_gone"))
    );
    for id in &ids[1..] {
        assert_eq!(rig.get(&file(id)).await.0, StatusCode::OK);
    }
}

#[tokio::test]
async fn the_file_and_the_shown_report_are_the_same() {
    let rig = Rig::new();
    let report = rig
        .draft(json!({"kind": "idea", "what": "Größer 🚀"}))
        .await;
    let id = report["id"].as_str().unwrap();
    let request = HttpRequest::get(format!("/api/feedback/{id}/file"));
    let answer = rig.ask(request, Body::empty()).await;
    let headers = answer.headers().clone();
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let name = headers[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(name.starts_with("attachment; filename=\"star-map-companion-report-"));
    assert!(name.ends_with(".json\""));
    assert_eq!(read(answer).await.1, report);
}

#[tokio::test]
async fn other_sites_can_neither_make_nor_send_a_report() {
    let rig = Rig::new();
    let report = rig.draft(json!({"kind": "idea", "what": "x"})).await;
    let id = report["id"].as_str().unwrap();
    let send = json!({"id": id, "screenshot": null}).to_string();
    let file = format!("/api/feedback/{id}/file");
    let draft = json!({"kind": "idea", "what": "x"}).to_string();
    for (method, path, body) in [
        ("POST", DRAFT, draft.clone()),
        ("POST", SEND, send),
        ("GET", &*file, String::new()),
    ] {
        for (name, value) in [
            ("origin", "https://evil.example"),
            ("origin", "null"),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-site", "same-site"),
        ] {
            let request = || {
                let request = HttpRequest::builder().method(method).uri(path);
                request
                    .header(name, value)
                    .header(header::CONTENT_TYPE, "application/json")
            };
            let answer = rig.ask(request(), body.clone()).await;
            assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{path} {value}");
            // A paired device's own guard looks at the origin before this.
            if name == "sec-fetch-site" {
                let request = request().body(Body::from(body.clone())).unwrap();
                let answer = rig.phone.clone().oneshot(request).await.unwrap();
                assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{path} {value}");
            }
        }
    }
    // What a form of another site could send without being asked.
    let request = HttpRequest::post(DRAFT).header(header::CONTENT_TYPE, "text/plain");
    let (status, answer) = read(rig.ask(request, draft).await).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(answer["code"], "bad_request");
}

#[tokio::test]
async fn only_pictures_can_be_sent_along() {
    let rig = Rig::new();
    let report = rig.draft(json!({"kind": "idea", "what": "x"})).await;
    let big = "/9j/".to_owned() + &"AAAA".repeat(PICTURE_BYTES / 3);
    for (kind, data, code) in [
        ("image/jpeg", "/9j/4AAQSkZJRgAB", "not_offered"),
        ("image/png", "iVBORw0KGgoAAAAN", "not_offered"),
        ("image/webp", "UklGRgAAAABXRUJQ", "not_offered"),
        ("image/webp", "UklGRgAAAABXRUJR", "bad_picture"),
        ("image/png", "/9j/4AAQSkZJRgAB", "bad_picture"),
        ("image/svg+xml", "PHN2Zz48L3N2Zz4=", "bad_picture"),
        ("image/jpeg", "", "bad_picture"),
        ("image/jpeg", "/9j/4AAQSkZJRgA", "bad_picture"),
        ("image/jpeg", "/9j/ 4AAQSkZJRg", "bad_picture"),
        ("image/jpeg", "/9j=/9j/", "bad_picture"),
        ("image/jpeg", &big, "too_large"),
    ] {
        let picture = json!({"type": kind, "data": data});
        let body = json!({"id": report["id"], "screenshot": picture});
        let (status, answer) = rig.post(SEND, &body).await;
        assert!(status.is_client_error());
        assert_eq!(
            answer["code"],
            code,
            "{kind} {}",
            &data[..data.len().min(20)]
        );
    }
    let (_, answer) = rig.post(SEND, &json!({"id": "nothing"})).await;
    assert_eq!(answer["code"], "draft_gone");
    assert_eq!(peek("/9j/4A==").unwrap(), (4, vec![0xff, 0xd8, 0xff]));
}

fn decoded(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, more @ ..] = rest {
        if *first == b'%' {
            let code = std::str::from_utf8(&more[..2]).unwrap();
            bytes.push(u8::from_str_radix(code, 16).unwrap());
            rest = &more[2..];
        } else {
            bytes.push(*first);
            rest = more;
        }
    }
    String::from_utf8(bytes).unwrap()
}

#[tokio::test]
async fn the_public_address_has_the_facts_and_is_never_too_long() {
    let rig = Rig::new();
    let start = "https://github.com/Neqael1/star-map-companion/issues/new?title=";
    for (what, expected) in [
        ("Wrong & station #1 `x`?".to_owned(), String::new()),
        ("🚀".repeat(WHAT / 2), "é%".repeat(EXPECTED / 2)),
        ("x".repeat(WHAT), "🚀".repeat(EXPECTED / 2)),
        ("€\n".repeat(WHAT / 2), "short".into()),
    ] {
        let report = rig
            .draft(
                json!({"kind": "mission", "what": what, "expected": expected,
                "plan": {"ship": "avenger-titan", "chosenShip": "avenger-titan"},
                "ship": "avenger-titan", "browser": "\u{1f680}".repeat(100), "mission": CONTRACT,
                "screen": "é".repeat(40), "with": {"plan": true, "log": true}}),
            )
            .await;
        let id = report["id"].as_str().unwrap();
        let (_, answer) = rig.get(&format!("/api/feedback/{id}/public")).await;
        let url = answer["url"].as_str().unwrap();
        assert!(url.len() <= URL, "{}", url.len());
        let rest = url.strip_prefix(start).unwrap();
        let (title, body) = rest.split_once("&body=").unwrap();
        assert!(!title.contains('&') && !body.contains(['&', '#', ' ', '\n']));
        let (title, body) = (decoded(title), decoded(body));
        assert!(title.starts_with("Mission or station: "));
        let is_whole = body.contains(report["what"].as_str().unwrap());
        assert_eq!(is_whole, !body.contains(SHORTENED), "{body}");
        assert_eq!(body.contains("What I expected"), !expected.is_empty());
        assert!(body.contains("- Ship: `Aegis Avenger Titan`"));
        assert!(body.contains("- Fingerprint: `mission/aaaa-1/delivery-1-unknown`"));
        assert!(body.contains("save the report as a file"));
        for private in ["HaulCargo", "missions", CONTRACT] {
            assert!(!body.contains(private), "{private}");
        }
        assert_eq!(
            encoded(&body).len() + encoded(&title).len() + start.len() + 6,
            url.len()
        );
    }
}

#[test]
fn names_of_the_computer_are_known() {
    let mut words = Words::default();
    words.add_system(["Jane Doe".to_owned(), "user".into()]);
    assert_eq!(
        words.clean_error("for jane doe, a user"),
        "for [name], a user"
    );
    for name in users() {
        assert!(!name.contains(['/', '\\']), "only the last part of a path");
    }
}

#[tokio::test]
async fn a_long_log_does_not_hold_up_the_rest_of_the_app() {
    let line = "<2026-01-02T03:04:05.678Z> [Notice] <X> Player[Test_Pilot] does this and that\n";
    let text = line.repeat(12 * 1024 * 1024 / line.len()) + &log();
    let rig = Rig::reading(move || {
        Some(Recent {
            start: String::new(),
            text: text.clone(),
        })
    });
    let body = json!({"kind": "mission", "what": "x", "mission": CONTRACT, "with": {"log": true}});
    // Everything here is on one thread, so the page only gets its answer first
    // if the report is made on another.
    let done = std::cell::Cell::new(false);
    let making = async {
        let report = rig.draft(body).await;
        done.set(true);
        report
    };
    let asking = async {
        tokio::task::yield_now().await;
        let answer = rig.get("/api/feedback/nothing/file").await;
        assert_eq!(answer.0, StatusCode::NOT_FOUND);
        assert!(!done.get());
    };
    let (report, ()) = tokio::join!(making, asking);
    assert_eq!(report["log"]["lines"].as_array().unwrap().len(), 3);
}

/// Every text in `value`, with the names of fields that could have been typed.
fn texts(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) => vec![text],
        Value::Array(items) => items.iter().flat_map(texts).collect(),
        Value::Object(items) => items
            .iter()
            .flat_map(|(name, value)| std::iter::once(&**name).chain(texts(value)))
            .collect(),
        _ => Vec::new(),
    }
}

#[tokio::test]
async fn the_server_finds_nothing_to_change_in_a_report() {
    let odd = "\u{feff} a\u{202e}b\r\nc \u{ad}\u{2028} \u{e0041}\u{7}d\u{a0} ";
    let title = format!("Contract Accepted: Small{odd} Haul").replace("\r\n", " ");
    let text = log().replace("Contract Accepted: Small Haul", &title);
    let rig = Rig::reading(move || {
        Some(Recent {
            start: String::new(),
            text: text.clone(),
        })
    });
    let stop = json!({"location": "everus", "cargo": [{"commodity": odd, "amount": 1}],
        "boxes": [{"commodity": odd, "counts": {}}]});
    let mission = json!({"id": "m1", "title": odd, "pickups": [stop], "deliveries": [],
        "log": {"id": CONTRACT, "objective": odd}});
    let lot = format!("m1:{odd}:everus:0");
    let body = json!({"kind": "other", "what": odd, "expected": odd, "screen": odd,
        "browser": odd, "mission": "m1", "errors": [{"at": 1, "text": odd}],
        "plan": {"missions": [mission], "pins": {"avenger-titan": {lot: []}}},
        "with": {"plan": true, "log": true, "errors": true}});
    let report = rig.draft(body).await;
    assert_eq!(report["what"], "ab\nc \u{2028} d");
    assert_eq!(report["screen"], "ab c d");
    assert!(report["log"]["lines"].as_array().unwrap().len() > 1);
    for text in texts(&report) {
        assert_eq!(text, written(text), "{text:?}");
    }
    for name in ["screen", "ship", "fingerprint", "from"] {
        let text = report[name].as_str().unwrap_or("x");
        assert_eq!(text, short(text, 200));
        assert!(!text.is_empty(), "nothing is null");
    }
    let empty = rig
        .draft(json!({"kind": "idea", "what": "x", "screen": " "}))
        .await;
    assert_eq!(empty["screen"], Value::Null);
    assert_eq!(empty["app"]["browser"], Value::Null);
}

#[tokio::test]
async fn a_report_always_fits_and_says_what_was_left_out() {
    let small = json!({"kind": "idea", "what": "x"});
    let (_, answer) = Rig::new().post(DRAFT, &small).await;
    assert_eq!(answer["left_out"], json!([]));

    let line = log().lines().nth(2).unwrap().to_owned();
    let many = format!("{}\n{}", log(), vec![line; 900].join("\n"));
    let rig = Rig::reading(move || {
        Some(Recent {
            start: String::new(),
            text: many.clone(),
        })
    });
    let cargo = vec![json!({"commodity": "é".repeat(80), "amount": 1, "unit": "SCU"}); 30];
    let stops = vec![json!({"location": "everus", "cargo": cargo, "boxes": cargo}); 25];
    let mission = json!({"id": "m1", "title": "x", "pickups": stops, "deliveries": stops,
        "log": {"id": CONTRACT}});
    let errors = vec![json!({"at": 1, "text": "🚀".repeat(ERROR)}); 30];
    let body = json!({"kind": "mission", "what": "\"".repeat(WHAT), "expected": "\\".repeat(EXPECTED),
        "mission": "m1", "errors": errors, "plan": {"missions": [mission]},
        "with": {"plan": true, "log": true, "errors": true}});
    let (status, answer) = rig.post(DRAFT, &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["left_out"].as_array().unwrap().len(), 2);
    let report = &answer["report"];
    assert!(report.to_string().len() <= REPORT_BYTES);
    assert!(report["mission"].to_string().len() <= 128 * 1024);
    assert_eq!(report["mission"]["pickups"].as_array().unwrap().len(), 25);
    assert_eq!(
        report["log"]["lines"].as_array().unwrap().len(),
        excerpt::LINES
    );
}

#[tokio::test]
async fn a_paired_device_gets_the_log_only_of_what_it_is_shown() {
    let open = |id: &str, template: &str| {
        log()
            .replace(CONTRACT, id)
            .replace("HaulCargo_AToB", template)
    };
    let ended = |id: &str| {
        format!(
            "<2026-01-02T03:05:05.678Z> [Notice] <EndMission> Ending mission for player. MissionId[{id}] Player[X_1] PlayerId[200000000001] CompletionType[Complete] Reason[Mission Ended]"
        )
    };
    let id = |last: u8| format!("11111111-2222-4333-8444-55555555555{last}");
    let (hauling, bounty, over, planned) = (id(1), id(2), id(3), id(4));
    let text = [
        open(&hauling, "HaulCargo_AToB"),
        open(&bounty, "HeadHunters_Bounty"),
        open(&over, "HaulCargo_AToB"),
        ended(&over),
        open(&planned, "HaulCargo_AToB"),
        ended(&planned),
    ]
    .join("\n");
    let rig = Rig::reading(move || {
        Some(Recent {
            start: String::new(),
            text: text.clone(),
        })
    });
    let mission = |contract: &str| json!({"id": "m1", "title": "x", "pickups": [], "deliveries": [], "log": {"id": contract}});
    let ask = async |router: &Router, method: &str, path: &str, body: &Value| {
        let request = HttpRequest::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, HOST)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()));
        read(router.clone().oneshot(request.unwrap()).await.unwrap()).await
    };
    let path = "/api/shared-plan";
    let (_, before) = ask(&rig.desktop, "GET", path, &Value::Null).await;
    let plan = json!({"base": before["revision"], "plan": {"missions": [mission(&planned)]}});
    let (status, _) = ask(&rig.desktop, "PUT", path, &plan).await;
    assert_eq!(status, StatusCode::OK);
    for (contract, is_shown) in [
        (&hauling, true),
        (&planned, true),
        (&bounty, false),
        (&over, false),
    ] {
        // Asked for as it is, and through a plan that the device made up.
        let mut made_up = json!({"missions": [mission(contract)]});
        made_up["missions"][0]["title"] = json!("Small Haul");
        made_up["missions"][0]["telemetry"] = json!({"title": "Small Haul"});
        for (mission, plan) in [(&**contract, Value::Null), ("m1", made_up)] {
            let body = json!({"kind": "mission", "what": "x", "mission": mission, "plan": plan,
                "with": {"log": true}});
            for (router, gets_it) in [(&rig.desktop, true), (&rig.phone, is_shown)] {
                let (_, draft) = ask(router, "POST", DRAFT, &body).await;
                let log = &draft["report"]["log"];
                assert_eq!(log.is_object(), gets_it, "{contract} {mission}");
                let read = draft["report"]["fingerprint"] == "mission/aaaa-1/delivery-1-unknown";
                assert_eq!(read, gets_it, "{contract} {mission}");
                // A title that is only known from telemetry says that the log lacks it.
                let title = draft["report"]["mission"]["title"].as_str();
                let is_kept = title.is_none_or(|title| title == "Small Haul");
                assert_eq!(is_kept, gets_it || title.is_none() || SHARED_TELEMETRY);
            }
        }
    }
}

#[tokio::test]
async fn a_report_says_so_if_the_log_named_players() {
    let named = log().replace("Small Haul", "Haul for Zed_Zulu") + "\nPlayer[Zed_Zulu]";
    let rig = Rig::reading(move || {
        Some(Recent {
            start: String::new(),
            text: named.clone(),
        })
    });
    let body = json!({"kind": "mission", "what": "x", "mission": CONTRACT, "with": {"log": true}});
    let (_, answer) = rig.post(DRAFT, &body).await;
    assert!(!answer.to_string().contains("Zed"));
    let left_out = answer["left_out"].as_array().unwrap();
    assert_eq!(left_out.len(), 1);
    assert!(left_out[0].as_str().unwrap().contains("names"));
}
