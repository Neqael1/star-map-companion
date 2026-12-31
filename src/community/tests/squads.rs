//! Squads, and what is left of the ship and the place while nobody can share them.

#[cfg(not(feature = "shared-telemetry"))]
use super::live::off;
use super::live::{eventually, squads, state_with};
use super::*;
use crate::{
    community::share::*,
    telemetry::{SHARED_TELEMETRY, Snapshot, Vehicle},
};

pub const STATUS: &str = "PUT /v1/live/status";
pub const SHARE: &str = "/api/community/live/share";

/// Long enough for whatever shouldn't happen.
pub const A_WHILE: Duration = Duration::from_millis(400);

/// All there is in a snapshot, most of which is nobody's business.
pub fn flying(ship: &str, place: &[&str]) -> Option<Snapshot> {
    Some(Snapshot {
        location: place.iter().map(|&name| name.to_owned()).collect(),
        contract_id: Some("contract-7".into()),
        title: Some("Private Haul".into()),
        giver: Some("Private Giver".into()),
        objective: Some("Deliver 1/2".into()),
        completed: Some(1),
        total: Some(2),
        ends_at: Some(99),
        vehicle: Some(Vehicle {
            name: ship.into(),
            class_name: format!("XX_{ship}"),
        }),
        balance: Some(123_456),
    })
}

pub fn at_lorville(ship: &str) -> Option<Snapshot> {
    flying(ship, &["Stanton", "Hurston", "Lorville"])
}

pub fn told(ship: &str) -> Value {
    json!({"status": {"ship": {"name": ship, "class": format!("XX_{ship}")},
        "place": ["Stanton", "Hurston", "Lorville"]}})
}

pub fn nothing() -> Value {
    json!({"status": null})
}

impl Fake {
    /// Every status it was sent, in order.
    pub fn statuses(&self) -> Vec<Value> {
        let script = self.script();
        let sent = script.sent.iter().filter(|(line, _)| line == STATUS);
        sent.map(|(_, body)| body.clone()).collect()
    }

    /// Answers like this to a ship and a place, and to nothing else.
    pub fn refuse_status(&self, fault: Option<Fault>) {
        self.script().live.status = fault;
    }

    /// Say this now and on every new stream.
    pub fn shows(&self, party: Value) {
        let state = state_with(party);
        self.greet(&state);
        self.say(&state);
    }
}

pub type Say = Box<dyn Fn(Option<Snapshot>, Duration)>;

impl App {
    /// Signed in, with a game that says what the test wants.
    pub async fn in_game(name: &str, fake: &Fake) -> (Self, Say) {
        let app = Self::signed_in_live(name, fake).await;
        let (game, say) = TelemetryService::scripted();
        app.community.share(&game);
        (app, Box::new(say))
    }

    async fn in_party(&self) {
        eventually("party", async || self.live().await["party"].is_object()).await;
    }
}

#[tokio::test]
async fn squads_and_places_are_checked_like_everything_from_a_server() {
    let mut party =
        squads(json!({"ship": {"name": "\u{202e}", "class": ""}, "place": ["", "<b>x</b>"]}));
    party["squads"][0]["lead"] = json!("a1"); // Not in it.
    party["squads"][1]["name"] = json!(" \u{7} ");
    party["squads"][1]["lead"] = json!("nobody");
    let long = "x".repeat(500);
    let members = party["members"].as_array_mut().unwrap();
    members.push(
        json!({"id": "a3", "name": "Ada", "online": true, "squad": "gone",
        "status": {"ship": {"name": long, "class": "c"}, "place": [long]}}),
    );
    members.push(
        json!({"id": "a4", "name": "Cy", "online": true, "squad": "s2",
        "status": {"ship": null, "place": vec!["x"; PLACE_LIMIT + 1]}}),
    );
    let fake = Fake::live(&state_with(party)).await;
    let app = App::signed_in_live("share-checked", &fake).await;
    app.in_party().await;
    let party = app.live().await["party"].clone();
    assert_eq!(
        party["squads"],
        json!([{"id": "s1", "name": "Alpha", "lead": null},
            {"id": "s2", "name": "Unnamed squad", "lead": null}])
    );
    let member = |at: usize| party["members"][at].clone();
    assert_eq!(member(1)["squad"], "s1");
    assert_eq!(member(2).get("squad"), None);
    if !SHARED_TELEMETRY {
        // Older apps may still share something through an older server.
        for at in 0..4 {
            assert_eq!(member(at).get("status"), None);
        }
        return;
    }
    // It is the page that shows text as text.
    assert_eq!(
        member(0)["status"],
        json!({"ship": null, "place": ["<b>x</b>"]})
    );
    assert_eq!(member(1)["status"]["place"], json!(["Stanton", "Lorville"]));
    let cut = "x".repeat(80);
    assert_eq!(
        member(2)["status"],
        json!({"ship": {"name": cut, "class": "c"}, "place": [cut]})
    );
    assert_eq!(member(3).get("status"), None);
}

#[tokio::test]
async fn squads_are_passed_on() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let app = App::signed_in_live("share-squads", &fake).await;
    app.in_party().await;
    let squad = "/api/community/party/squads/s1";
    let member = "/api/community/party/members/a2/squad";
    for (method, path, body) in [
        (
            "POST",
            "/api/community/party/squads",
            json!({"name": "Alpha"}),
        ),
        ("PUT", squad, json!({"name": "Beta"})),
        ("PUT", squad, json!({"lead": "a2"})),
        ("PUT", squad, json!({"lead": null})),
        ("PUT", squad, json!({"name": "Beta", "lead": null})),
        ("DELETE", squad, Value::Null),
        ("PUT", member, json!({"squad": "s1"})),
        ("PUT", member, json!({"squad": null})),
    ] {
        let answer = app.act(method, path, body.clone()).await;
        assert_eq!(answer["party"]["squads"][0]["name"], "Alpha");
        let status = answer["party"]["members"][1].get("status");
        assert_eq!(status.is_some(), SHARED_TELEMETRY);
        let line = format!("{method} {}", path.replace("/api/community", "/v1"));
        assert_eq!(fake.script().sent.last(), Some(&(line, body)));
    }

    let sent = fake.script().sent.len();
    let long = "x".repeat(NAME_LIMIT + 1);
    for (method, path, body) in [
        ("POST", "/api/community/party/squads", json!({"name": long})),
        ("PUT", squad, json!({"name": long})),
        ("PUT", squad, json!({"lead": "../me"})),
        ("PUT", "/api/community/party/squads/..%2Fme", json!({})),
        ("DELETE", "/api/community/party/squads/a%3Fb", Value::Null),
        ("PUT", member, json!({"squad": "../me"})),
        (
            "PUT",
            "/api/community/party/members/..%2Fme/squad",
            json!({"squad": null}),
        ),
    ] {
        app.refused(method, path, body).await;
    }
    // Left out isn't the same as none.
    let (status, _) = app.send("PUT", member, json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(fake.script().sent.len(), sent);

    // The server's allowance for squads is back within seconds.
    for (seconds, wait) in [(5, "a few seconds"), (60, "a minute"), (900, "later")] {
        fake.fault(Some(Fault::Busy(seconds)));
        let message = app.refused("PUT", member, json!({"squad": "s1"})).await;
        assert!(message.contains(wait), "{message}");
    }
}

#[tokio::test]
async fn neither_a_phone_nor_another_site_can_share() {
    let app = App::new("share-desktop");
    app.sign_in(&Fake::start().await).await;
    let (phone, desktop) = phone_and_desktop(&app.community);
    let here = if SHARED_TELEMETRY {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    for (router, site, expected) in [
        (&phone, "same-origin", StatusCode::NOT_FOUND),
        (&desktop, "cross-site", StatusCode::FORBIDDEN),
        (&desktop, "same-origin", here),
    ] {
        let request = Request::put(SHARE)
            .header(header::HOST, HOST)
            .header("sec-fetch-site", site)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"on": true}"#))
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected, "{site}");
        let on = expected == StatusCode::OK;
        assert_eq!(settings::shares_place_as(&app.file).is_some(), on);
    }
}

#[tokio::test]
async fn what_was_agreed_to_before_the_pause_does_not_count_afterwards() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let mut app = App::new("share-long-ago");
    app.sign_in(&fake).await;
    let kept = fs::read_to_string(&app.file).unwrap();
    let mut kept: Value = serde_json::from_str(&kept).unwrap();
    // As 0.13 leaves it for this account. No version in between has ever run.
    kept["shares_as"] = json!(app.community.account().unwrap());
    fs::write(&app.file, kept.to_string()).unwrap();
    app.restart();
    assert!(!fs::read_to_string(&app.file).unwrap().contains("shares_as"));
    app.community.start();
    let (game, say) = TelemetryService::scripted();
    app.community.share(&game);
    say(at_lorville("Mule"), Duration::ZERO);
    app.in_party().await;
    sleep(A_WHILE).await;
    assert_eq!(app.live().await["share"]["on"], false);
    assert_eq!(fake.seen(STATUS), 0);
}

#[cfg(not(feature = "shared-telemetry"))]
#[tokio::test]
async fn nothing_is_shared_whatever_was_chosen_before() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let mut app = App::new("paused-chosen");
    app.sign_in(&fake).await;
    let mira = app.community.account();
    settings::set_shares_place_as(&app.file, mira.clone()).unwrap();
    app.restart();
    app.community.start();
    // Whoever wants to share again one day has to say so then.
    assert!(
        !fs::read_to_string(&app.file)
            .unwrap()
            .contains("shares_place_as")
    );
    let (game, say) = TelemetryService::scripted();
    app.community.share(&game);
    say(at_lorville("Mule"), Duration::ZERO);
    app.in_party().await;
    // Not even if it gets into the file while the app runs.
    settings::set_shares_place_as(&app.file, mira).unwrap();
    let problem = app.refused("PUT", SHARE, json!({"on": true})).await;
    assert_eq!(problem, PAUSED);
    let answer = app.act("PUT", SHARE, json!({"on": false})).await;
    assert_eq!(answer["share"], off("off"));
    assert_eq!(answer["share"]["state"], "paused");
    say(at_lorville("Raft"), Duration::ZERO);
    sleep(A_WHILE).await;
    assert_eq!(fake.seen(STATUS), 0);
}

#[cfg(not(feature = "shared-telemetry"))]
#[tokio::test]
async fn what_was_shared_before_the_update_is_taken_back() {
    let seen = squads(told("Mule")["status"].clone());
    let fake = Fake::live(&state_with(seen.clone())).await;
    // Also if that doesn't work at once.
    fake.refuse_status(Some(Fault::Status(500, "oops")));
    let (app, say) = App::in_game("paused-left", &fake).await;
    say(at_lorville("Mule"), Duration::ZERO);
    eventually("tried", async || fake.seen(STATUS) >= 2).await;
    assert_eq!(app.live().await["share"]["lingering"], true);
    fake.refuse_status(None);
    eventually("taken", async || {
        let live = app.live().await;
        live["connected"] == true && live["share"]["lingering"] == false
    })
    .await;
    // What the server goes on showing is from another computer.
    let sent = fake.statuses().len();
    fake.shows(seen);
    eventually("elsewhere", async || {
        app.live().await["share"]["elsewhere"] == true
    })
    .await;
    assert_eq!(app.live().await["party"]["members"][0].get("status"), None);
    sleep(A_WHILE).await;
    assert_eq!(fake.statuses().len(), sent);
    assert!(fake.statuses().iter().all(|it| *it == nothing()));
}
