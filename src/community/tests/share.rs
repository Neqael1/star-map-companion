//! What the party is told about the ship and the place, and when.

use super::live::{eventually, off, squads, state_with};
use super::*;
use crate::{
    community::share::*,
    telemetry::{Snapshot, Vehicle},
    telemetry_service::MAX_AGE,
};

const STATUS: &str = "PUT /v1/live/status";
const SHARE: &str = "/api/community/live/share";
/// Long enough for whatever shouldn't happen.
const A_WHILE: Duration = Duration::from_millis(400);

/// All there is in a snapshot, most of which is nobody's business.
fn flying(ship: &str, place: &[&str]) -> Option<Snapshot> {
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

fn at_lorville(ship: &str) -> Option<Snapshot> {
    flying(ship, &["Stanton", "Hurston", "Lorville"])
}

fn told(ship: &str) -> Value {
    json!({"status": {"ship": {"name": ship, "class": format!("XX_{ship}")},
        "place": ["Stanton", "Hurston", "Lorville"]}})
}

fn nothing() -> Value {
    json!({"status": null})
}

impl Fake {
    /// Every status it was sent, in order.
    fn statuses(&self) -> Vec<Value> {
        let script = self.script();
        let sent = script.sent.iter().filter(|(line, _)| line == STATUS);
        sent.map(|(_, body)| body.clone()).collect()
    }

    /// Until the server has this. The app doesn't have the answer yet, so what it
    /// makes of that has to be waited for too.
    async fn is_told(&self, status: Value) {
        let what = status.to_string();
        eventually(&what, async || self.statuses().last() == Some(&status)).await;
    }

    /// Answers like this to a ship and a place, and to nothing else.
    fn refuse_status(&self, fault: Option<Fault>) {
        self.script().live.status = fault;
    }

    /// Say this now and on every new stream.
    fn shows(&self, party: Value) {
        let state = state_with(party);
        self.greet(&state);
        self.say(&state);
    }
}

type Say = Box<dyn Fn(Option<Snapshot>, Duration)>;

impl App {
    /// Signed in, with a game that says what the test wants.
    async fn in_game(name: &str, fake: &Fake) -> (Self, Say) {
        let app = Self::signed_in_live(name, fake).await;
        let (game, say) = TelemetryService::scripted();
        app.community.share(&game);
        (app, Box::new(say))
    }

    async fn share(&self, on: bool) -> Value {
        self.act("PUT", SHARE, json!({"on": on})).await
    }

    async fn shares(&self, state: &str) {
        eventually(state, async || self.live().await["share"]["state"] == state).await;
    }

    /// What the page shows of the player.
    async fn own_status(&self) -> Value {
        self.live().await["party"]["members"][0]["status"].clone()
    }

    /// Shares the ship "Mule" and has told the party so.
    async fn sharing(name: &str, fake: &Fake) -> (Self, Say) {
        let (app, say) = Self::in_game(name, fake).await;
        say(at_lorville("Mule"), Duration::ZERO);
        app.share(true).await;
        fake.is_told(told("Mule")).await;
        app.shares("sharing").await;
        (app, say)
    }
}

#[tokio::test]
async fn nothing_is_sent_before_the_player_wants_it() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::in_game("share-off", &fake).await;
    say(at_lorville("Mule"), Duration::ZERO);
    app.shares("off").await;
    sleep(A_WHILE).await;
    assert_eq!(app.live().await["share"], off("off"));
    assert_eq!(fake.seen(STATUS), 0);
}

#[tokio::test]
async fn only_the_ship_and_the_place_are_sent() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-only", &fake).await;
    // The page sees at once what the party sees.
    let mira = &app.live().await["party"]["members"][0];
    assert_eq!(mira["status"], told("Mule")["status"]);

    say(None, Duration::ZERO);
    fake.is_told(nothing()).await;
    say(
        flying("Bo\u{202e}at", &[" ", "Stanton", "x\ty"]),
        Duration::ZERO,
    );
    let cleaned = json!({"status": {"ship": {"name": "Boat", "class": "XX_Boat"},
        "place": ["Stanton", "xy"]}});
    fake.is_told(cleaned).await;
    // On foot, and deeper than the server takes.
    let long = "é".repeat(100);
    let deep = ["Stanton", "2", "3", "4", "5", "6", "7", "8", "9", &long];
    let mut on_foot = flying("", &deep).unwrap();
    on_foot.vehicle = None;
    say(Some(on_foot), Duration::ZERO);
    let cut = "é".repeat(80);
    let place = ["Stanton", "4", "5", "6", "7", "8", "9", &cut];
    fake.is_told(json!({"status": {"ship": null, "place": place}}))
        .await;
    let script = fake.script();
    let all = format!("{:?}{:?}", script.sent, script.seen);
    for private in ["Private", "contract", "123456", "Deliver"] {
        assert!(!all.contains(private), "{private}");
    }
}

#[tokio::test]
async fn nothing_is_sent_where_nobody_should_get_it() {
    let mut old = squads(json!(null));
    old.as_object_mut().unwrap().remove("squads");
    // Without a party, and with a server that knows no squads.
    for (party, state) in [(json!(null), "no_party"), (old, "unsupported")] {
        let fake = Fake::live(&state_with(party)).await;
        let (app, say) = App::in_game(&format!("share-{state}"), &fake).await;
        say(at_lorville("Mule"), Duration::ZERO);
        app.share(true).await;
        app.shares(state).await;
        sleep(A_WHILE).await;
        assert_eq!(fake.seen(STATUS), 0, "{state}");
        // And as soon as there is a party that can be told, it is.
        fake.shows(squads(json!(null)));
        fake.is_told(told("Mule")).await;
    }
}

#[tokio::test]
async fn the_party_is_told_of_changes_but_not_more_often_than_the_server_likes() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (_app, say) = App::sharing("share-changes", &fake).await;
    let (started, before) = (Instant::now(), fake.statuses().len());
    for number in 0..100 {
        say(at_lorville(&format!("Ship{number}")), Duration::ZERO);
        sleep(Duration::from_millis(5)).await;
    }
    fake.is_told(told("Ship99")).await;
    let most = started.elapsed().as_millis() / SEND_EVERY.as_millis() + 1;
    let sent = fake.statuses().len() - before;
    assert!((2..=most as usize).contains(&sent), "{sent} of {most}");
    // The same again is nothing new.
    let sent = fake.statuses().len();
    for _ in 0..20 {
        say(at_lorville("Ship99"), Duration::ZERO);
        sleep(SEND_EVERY / 5).await;
    }
    assert_eq!(fake.statuses().len(), sent);
}

#[tokio::test]
async fn without_the_game_the_party_sees_nothing() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-game", &fake).await;
    // Paused, or the connection to it is another one now.
    say(None, Duration::ZERO);
    fake.is_told(nothing()).await;
    app.shares("no_game").await;
    // It only stopped answering: what it said last counts for a few seconds.
    say(at_lorville("Raft"), Duration::ZERO);
    fake.is_told(told("Raft")).await;
    say(at_lorville("Raft"), MAX_AGE - Duration::from_millis(300));
    fake.is_told(nothing()).await;
    app.shares("no_game").await;
    // Said once, and again only when there is something to take back.
    let sent = fake.statuses().len();
    say(None, Duration::ZERO);
    sleep(A_WHILE).await;
    assert_eq!(fake.statuses().len(), sent);
}

#[tokio::test]
async fn a_game_that_names_neither_ship_nor_place_is_shared_as_that() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-empty", &fake).await;
    say(Some(Snapshot::default()), Duration::ZERO);
    let empty = json!({"ship": null, "place": []});
    fake.is_told(json!({"status": empty})).await;
    eventually("shown", async || app.own_status().await == empty).await;
    assert_eq!(app.live().await["share"]["state"], "sharing");
}

#[tokio::test]
async fn the_page_shows_what_the_party_sees_until_the_server_has_something_new() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-held", &fake).await;
    let hold = Arc::new(Notify::new());
    fake.script().hold = Some(hold.clone());
    let asked = fake.seen(STATUS);
    say(at_lorville("Raft"), Duration::ZERO);
    eventually("asked", async || fake.seen(STATUS) > asked).await;
    // The server hasn't taken it yet, so the others still see the old one.
    assert_eq!(fake.statuses(), [told("Mule")]);
    let live = app.live().await;
    assert_eq!(live["share"]["state"], "sharing");
    assert_eq!(app.own_status().await, told("Mule")["status"]);
    fake.script().hold = None;
    hold.notify_waiters();
    let new = told("Raft")["status"].clone();
    eventually("shown", async || app.own_status().await == new).await;
    assert_eq!(fake.statuses(), [told("Mule"), told("Raft")]);
}

#[tokio::test]
async fn what_got_no_answer_can_not_switch_it_on_again() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-unanswered", &fake).await;
    fake.fault(Some(Fault::Silent));
    say(at_lorville("Raft"), Duration::ZERO);
    app.shares("trying").await;
    fake.fault(None);
    let started = Instant::now();
    // The server says that it shows nothing, but the other may be on its way.
    let answer = app.share(false).await;
    assert_eq!(fake.statuses().last(), Some(&nothing()));
    assert_eq!(answer["share"]["on"], false);
    let opened = fake.opened();
    eventually("closed", async || fake.open_streams() == 0).await;
    eventually("opened", async || fake.opened() > opened).await;
    assert!(started.elapsed() >= GONE, "{:?}", started.elapsed());
}

#[tokio::test]
async fn the_party_is_told_again_after_the_server_has_lost_it() {
    let seen = squads(told("Mule")["status"].clone());
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (_app, _say) = App::sharing("share-lost", &fake).await;
    // A new connection, even if the server still shows it.
    fake.shows(seen.clone());
    let sent = fake.statuses().len();
    fake.hang_up();
    let more = async |than: usize| {
        eventually("again", async || fake.statuses().len() > than).await;
        fake.is_told(told("Mule")).await;
    };
    more(sent).await;
    // In another party, which knows nothing of it yet.
    let mut other = squads(json!(null));
    other["code"] = json!("ABC234");
    let sent = fake.statuses().len();
    fake.shows(other);
    more(sent).await;
}

#[tokio::test]
async fn a_server_that_takes_a_moment_to_show_it_is_not_told_again() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::in_game("share-moment", &fake).await;
    say(at_lorville("Mule"), Duration::ZERO);
    let started = Instant::now();
    app.share(true).await;
    // Something else in the party changes, and the state doesn't have it yet.
    while fake.statuses().len() < 2 {
        fake.shows(squads(json!(null)));
        sleep(Duration::from_millis(10)).await;
    }
    assert!(started.elapsed() >= SHOWN_BY, "{:?}", started.elapsed());
}

#[tokio::test]
async fn a_server_that_never_shows_it_is_not_asked_over_and_over() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (_app, _say) = App::sharing("share-never", &fake).await;
    // Each time it is accepted, and each time it isn't there after all.
    let (started, before) = (Instant::now(), fake.statuses().len());
    let tries = || fake.statuses().len() - before;
    while tries() < 2 || started.elapsed() < SEND_EVERY * 30 {
        fake.shows(squads(json!(null)));
        sleep(Duration::from_millis(10)).await;
    }
    let most = started.elapsed().as_millis() / SEND_EVERY.as_millis() / 2;
    assert!(tries() <= most as usize, "{} of {most}", tries());
}

#[tokio::test]
async fn what_goes_wrong_is_tried_again_and_harms_nothing_else() {
    let refused = r#"{"error": "signed_out", "message": "x"}"#;
    for fault in [
        Fault::Status(500, "oops"),
        Fault::Status(404, "404 page not found"),
        Fault::Status(401, refused),
        Fault::Busy(0),
    ] {
        let fake = Fake::live(&state_with(squads(json!(null)))).await;
        let (app, say) = App::in_game("share-wrong", &fake).await;
        say(at_lorville("Mule"), Duration::ZERO);
        fake.refuse_status(Some(fault));
        app.share(true).await;
        eventually("tries", async || fake.seen(STATUS) >= 3).await;
        app.shares("trying").await;
        // The sign-in stands, and its next check isn't put off.
        let status = app.status().await;
        let fine = (&json!("signed_in"), &Value::Null);
        assert_eq!((&status["state"], &status["message"]), fine);
        let asked = fake.seen("GET /v1/me");
        app.community.refresh().await;
        assert_eq!(fake.seen("GET /v1/me"), asked + 1);
        fake.refuse_status(None);
        app.shares("sharing").await;
        assert_eq!(app.live().await["connected"], true);
    }
}

#[tokio::test]
async fn a_server_that_wants_fewer_gets_fewer_but_is_still_told_to_show_nothing() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-busy", &fake).await;
    fake.refuse_status(Some(Fault::Busy(60)));
    say(at_lorville("Raft"), Duration::ZERO);
    fake.is_told(told("Raft")).await;
    app.shares("trying").await;
    let sent = fake.statuses().len();
    say(at_lorville("Hull"), Duration::ZERO);
    sleep(A_WHILE).await;
    assert_eq!(fake.statuses().len(), sent);
    fake.refuse_status(None);
    say(None, Duration::ZERO);
    fake.is_told(nothing()).await;
}

#[tokio::test]
async fn switching_it_off_takes_it_back_at_once() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-stop", &fake).await;
    let answer = app.share(false).await;
    // Not a moment later: the player has been told that it is off.
    assert_eq!(fake.statuses().last(), Some(&nothing()));
    assert_eq!(answer["share"], off("off"));
    assert_eq!(answer["party"]["members"][0].get("status"), None);
    let sent = fake.statuses().len();
    say(at_lorville("Raft"), Duration::ZERO);
    sleep(A_WHILE).await;
    assert_eq!(fake.statuses().len(), sent);
    assert_eq!(fake.opened(), 1);
}

#[tokio::test]
async fn switching_it_off_waits_for_what_is_on_its_way() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-order", &fake).await;
    let hold = Arc::new(Notify::new());
    fake.script().hold = Some(hold.clone());
    let asked = fake.seen(STATUS);
    say(at_lorville("Raft"), Duration::ZERO);
    eventually("asked", async || fake.seen(STATUS) > asked).await;
    let release = async {
        sleep(Duration::from_millis(200)).await;
        assert_eq!(fake.seen(STATUS), asked + 1, "one at a time");
        fake.script().hold = None;
        hold.notify_waiters();
    };
    tokio::join!(app.share(false), release);
    assert_eq!(&fake.statuses()[1..], [told("Raft"), nothing()]);
}

#[tokio::test]
async fn whoever_could_not_stop_sharing_is_told_so_and_the_stream_is_closed() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, _say) = App::sharing("share-stuck", &fake).await;
    fake.refuse_status(Some(Fault::Status(500, "oops")));
    let started = Instant::now();
    let problem = app.refused("PUT", SHARE, json!({"on": false})).await;
    let truth = "Your party may still see your ship and location for up to 3 more minutes.";
    assert!(problem.starts_with("Sharing is off now. ") && problem.ends_with(truth));
    let share = app.live().await["share"].clone();
    assert_eq!(
        (&share["on"], &share["lingering"]),
        (&json!(false), &json!(true))
    );
    // Without a stream, the server gives up on this device, even if it doesn't
    // hear that the stream is closed.
    eventually("closed", async || fake.open_streams() == 0).await;
    let opened = fake.opened();
    eventually("opened", async || fake.opened() > opened).await;
    assert!(started.elapsed() >= FORGOTTEN, "{:?}", started.elapsed());
    eventually("over", async || {
        app.live().await["share"]["lingering"] == false
    })
    .await;
    // It has been asked again and again to show nothing, and never anything else.
    assert!(fake.statuses().len() > 3);
    assert!(fake.statuses()[1..].iter().all(|it| *it == nothing()));
    let sent = fake.statuses().len();
    sleep(A_WHILE).await;
    assert_eq!(fake.statuses().len(), sent);
}

#[tokio::test]
async fn the_stream_comes_back_as_soon_as_the_server_has_been_told_after_all() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, _say) = App::sharing("share-late", &fake).await;
    fake.refuse_status(Some(Fault::Status(500, "oops")));
    app.refused("PUT", SHARE, json!({"on": false})).await;
    fake.refuse_status(None);
    fake.is_told(nothing()).await;
    eventually("back", async || {
        fake.open_streams() == 1 && app.live().await["connected"] == true
    })
    .await;
    // Switching it on again works as ever.
    app.share(true).await;
    fake.is_told(told("Mule")).await;
}

#[tokio::test]
async fn the_choice_is_kept_for_one_account_of_one_community() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let mut app = App::new("share-kept");
    // It belongs to an account, so without one there is no choice.
    app.refused("PUT", SHARE, json!({"on": true})).await;
    app.sign_in(&fake).await;
    app.share(true).await;
    let kept = fs::read_to_string(&app.file).unwrap();
    let kept: Value = serde_json::from_str(&kept).unwrap();
    assert_eq!(kept["shares_as"].as_str().unwrap().len(), 43, "no names");

    app.restart();
    app.community.start();
    let (game, say) = TelemetryService::scripted();
    app.community.share(&game);
    say(at_lorville("Mule"), Duration::ZERO);
    fake.is_told(told("Mule")).await;
    let out = json!({"everywhere": false});
    let sign_out = async || {
        app.act("POST", "/api/community/sign-out", out.clone())
            .await
    };

    // Somebody else in the same community, and the same ID in another one.
    sign_out().await;
    fake.script().account = Some(json!({"id": "a2", "name": "Bo", "role": "member"}));
    let elsewhere = Fake::live(&state_with(squads(json!(null)))).await;
    let sent = fake.statuses().len();
    for fake in [&fake, &elsewhere] {
        if app.status().await["state"] == "signed_out" {
            app.act("DELETE", "/api/community", Value::Null).await;
        }
        app.sign_in(fake).await;
        app.shares("off").await;
        // Off there says nothing about the other.
        app.share(false).await;
        sleep(A_WHILE).await;
        sign_out().await;
    }
    // Bo hasn't shared what this server shows of him, so at most he takes it back.
    assert!(fake.statuses()[sent..].iter().all(|it| *it == nothing()));
    assert_eq!(elsewhere.statuses().len(), 0);

    // The same account again.
    fake.script().account = None;
    app.act("DELETE", "/api/community", Value::Null).await;
    app.sign_in(&fake).await;
    app.shares("sharing").await;
    assert_eq!(fake.statuses().last(), Some(&told("Mule")));
    app.share(false).await;
    assert_eq!(settings::shares_as(&app.file), None);

    // What can't be kept isn't switched on, but always off.
    app.share(true).await;
    fs::write(&app.file, "{").unwrap();
    let problem = app.refused("PUT", SHARE, json!({"on": false})).await;
    assert!(problem.contains("Sharing is off now, but may be on again"));
    assert_eq!(app.live().await["share"]["on"], false);
    app.refused("PUT", SHARE, json!({"on": true})).await;
    assert_eq!(app.live().await["share"]["on"], false);
}

#[tokio::test]
async fn the_last_choice_stands_whatever_came_in_between() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, _say) = App::sharing("share-choices", &fake).await;
    for _ in 0..20 {
        // Off comes while on is still being saved.
        let body = |on: bool| json!({"on": on});
        let (on, off) = tokio::join!(app.act("PUT", SHARE, body(true)), async {
            tokio::task::yield_now().await;
            app.act("PUT", SHARE, body(false)).await
        });
        drop((on, off));
        assert_eq!(app.live().await["share"]["on"], false);
        assert_eq!(settings::shares_as(&app.file), None);
        assert_eq!(fake.statuses().last(), Some(&nothing()));
    }
}

#[tokio::test]
async fn what_was_left_behind_is_taken_back_whether_it_is_on_or_off_now() {
    let seen = squads(told("Mule")["status"].clone());
    for on in [true, false] {
        let fake = Fake::live(&state_with(seen.clone())).await;
        let mut app = App::new(&format!("share-crash-{on}"));
        app.sign_in(&fake).await;
        app.share(on).await;
        let before = fake.seen(STATUS);
        app.restart();
        app.community.start();
        let (game, _say) = TelemetryService::scripted();
        app.community.share(&game);
        eventually("told", async || fake.seen(STATUS) > before).await;
        assert_eq!(fake.statuses().last(), Some(&nothing()));
        assert_eq!(app.live().await["share"]["on"], on);
        // If the server goes on showing something, it is from another computer.
        eventually("elsewhere", async || {
            fake.shows(seen.clone());
            app.live().await["share"]["elsewhere"] == true
        })
        .await;
        sleep(A_WHILE).await;
        assert_eq!(fake.seen(STATUS), before + 1);
    }
}

#[tokio::test]
async fn closing_the_app_and_signing_out_end_it() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-close", &fake).await;
    app.community.close().await;
    assert_eq!(fake.statuses().last(), Some(&nothing()));
    let sent = fake.statuses().len();
    say(at_lorville("Raft"), Duration::ZERO);
    sleep(A_WHILE).await;
    assert_eq!(fake.statuses().len(), sent);
    assert!(
        settings::shares_as(&app.file).is_some(),
        "for the next start"
    );

    // The server ends it with the sign-in, and hears no more.
    let (app, say) = App::sharing("share-out", &fake).await;
    let body = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", body).await;
    let asked = fake.seen(STATUS);
    say(at_lorville("Raft"), Duration::ZERO);
    sleep(A_WHILE).await;
    assert_eq!(fake.seen(STATUS), asked);
}

#[tokio::test]
async fn what_another_computer_shares_is_not_hidden_from_the_player() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-two", &fake).await;
    let other = told("Raft")["status"].clone();
    fake.shows(squads(other.clone()));
    let own = async || app.own_status().await;
    eventually("the other's", async || own().await == other).await;
    // This one tells the party something new, which the server hasn't said yet.
    say(at_lorville("Hull"), Duration::ZERO);
    eventually("this one's", async || own().await == told("Hull")["status"]).await;
    let answer = app.share(false).await;
    assert_eq!(fake.statuses().last(), Some(&nothing()));
    assert_eq!(answer["party"]["members"][0]["status"], other);
    assert_eq!(answer["share"]["lingering"], false);
    eventually("said", async || {
        app.live().await["share"]["elsewhere"] == true
    })
    .await;
    // Once that one stops too, nothing is left.
    fake.shows(squads(json!(null)));
    eventually("nothing", async || own().await == Value::Null).await;
    assert_eq!(app.live().await["share"], off("off"));
}

#[tokio::test]
async fn a_new_connection_is_told_at_once_to_show_nothing() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-again", &fake).await;
    // The server wants to be left alone, for longer than this test takes.
    fake.refuse_status(Some(Fault::Busy(300)));
    say(None, Duration::ZERO);
    fake.is_told(nothing()).await;
    // Only once the app knows that this was refused, it closes the stream.
    eventually("closed", async || fake.open_streams() == 0).await;
    fake.refuse_status(None);
    let tried = fake.statuses().len();
    // As after the time it takes the server to forget this device.
    app.community.0.share.mend();
    eventually("told", async || fake.statuses().len() > tried).await;
    assert_eq!(fake.statuses().last(), Some(&nothing()));
}

#[tokio::test]
async fn it_can_be_switched_off_without_a_connection() {
    // The server is gone from the start, so nothing is known but the choice.
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let mut app = App::new("share-offline");
    app.sign_in(&fake).await;
    app.share(true).await;
    fake.fault(Some(Fault::Status(502, "gone")));
    app.restart();
    app.community.start();
    let (game, _say) = TelemetryService::scripted();
    app.community.share(&game);
    let asked = fake.seen("GET /v1/live");
    eventually("tried", async || fake.seen("GET /v1/live") > asked).await;
    let live = app.live().await;
    assert_eq!(
        (&live["connected"], &live["visible"]),
        (&json!(false), &Value::Null)
    );
    let problem = app.refused("PUT", SHARE, json!({"on": false})).await;
    assert!(problem.starts_with("Sharing is off now. "), "{problem}");
    // It may be from before the start, so the player still sees this.
    let share = app.live().await["share"].clone();
    assert_eq!(
        (&share["on"], &share["lingering"]),
        (&json!(false), &json!(true))
    );
    eventually("over", async || app.live().await == Value::Null).await;
}

#[tokio::test]
async fn who_could_not_sign_out_there_is_told_what_the_party_may_see() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    for on in [true, false] {
        let (app, _say) = App::sharing(&format!("share-leaves-{on}"), &fake).await;
        app.share(on).await;
        fake.fault(Some(Fault::Status(502, "gone")));
        let out = json!({"everywhere": false});
        let out = app.act("POST", "/api/community/sign-out", out).await;
        let message = out["message"].as_str().unwrap();
        assert_eq!(message.contains("3 more minutes"), on, "{message}");
        fake.fault(None);
    }
}

#[tokio::test]
async fn closing_does_not_wait_for_a_server_that_is_gone() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, _say) = App::sharing("share-gone", &fake).await;
    fake.fault(Some(Fault::Silent));
    let closing = timeout(Duration::from_secs(20), app.community.close());
    assert!(closing.await.is_ok());
}

#[tokio::test]
async fn leaving_the_party_ends_it_without_a_word() {
    let fake = Fake::live(&state_with(squads(json!(null)))).await;
    let (app, say) = App::sharing("share-leave", &fake).await;
    fake.greet(&state_with(json!(null)));
    app.act("DELETE", "/api/community/party", Value::Null).await;
    app.shares("no_party").await;
    let sent = fake.statuses().len();
    say(at_lorville("Raft"), Duration::ZERO);
    sleep(A_WHILE).await;
    app.share(false).await;
    assert_eq!(fake.statuses().len(), sent);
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
    app.shares("off").await;
    let party = app.live().await["party"].clone();
    assert_eq!(
        party["squads"],
        json!([{"id": "s1", "name": "Alpha", "lead": null},
            {"id": "s2", "name": "Unnamed squad", "lead": null}])
    );
    let member = |at: usize| party["members"][at].clone();
    // It is the page that shows text as text.
    assert_eq!(
        member(0)["status"],
        json!({"ship": null, "place": ["<b>x</b>"]})
    );
    assert_eq!(member(1)["status"]["place"], json!(["Stanton", "Lorville"]));
    assert_eq!(member(1)["squad"], "s1");
    assert_eq!(member(2).get("squad"), None);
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
    app.shares("off").await;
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
    for (router, site, expected) in [
        (&phone, "same-origin", StatusCode::NOT_FOUND),
        (&desktop, "cross-site", StatusCode::FORBIDDEN),
        (&desktop, "same-origin", StatusCode::OK),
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
        assert_eq!(settings::shares_as(&app.file).is_some(), on);
    }
}
