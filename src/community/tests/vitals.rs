//! How the player is doing, shared with the party by those who want that.

use super::live::{eventually, squads, state_with};
use super::{
    board::*,
    squads::{SHARE, STATUS},
    *,
};
use crate::{
    community::share::{VITALS_AGAIN, VITALS_LONGEST, VITALS_PATIENCE},
    vitals::Vitals,
};

const SENT: &str = "PUT /v1/live/vitals";

/// Long enough for whatever shouldn't happen.
const A_WHILE: Duration = Duration::from_millis(400);

/// Everything there is, as the server takes it.
fn hammerhead(health: u8) -> Value {
    json!({
        "vehicle": {"name": "Aegis Hammerhead", "class": "AEGS_Hammerhead", "kind": "ship",
            "health": health, "shields": {"level": 90, "faces": [100, 80, 0, 100]},
            "warnings": ["missile", "hit"], "decoys": 40, "noise": 5,
            "weapons": {"ready": 5, "total": 6}, "landed": false, "mode": "scm",
            "quantum": {"state": "traveling", "destination": "Daymar", "eta": 42}},
        "player": {"health": 100, "oxygen": 98, "hunger": 60, "thirst": 55,
            "condition": "up", "seat": "pilot"},
    })
}

fn vitals(vitals: Value) -> Option<Vitals> {
    Some(serde_json::from_value(vitals).unwrap())
}

/// A party on a server that takes vitals.
fn party() -> Value {
    let mut party = squads(json!(null));
    party["vitals"] = true.into();
    party
}

fn line(members: Value) -> String {
    format!("{}\n", json!({"type": "vitals", "members": members}))
}

impl Fake {
    /// All that it was sent, in order.
    fn vitals(&self) -> Vec<Value> {
        let script = self.script();
        let sent = script.sent.iter().filter(|(line, _)| line == SENT);
        sent.map(|(_, body)| body["vitals"].clone()).collect()
    }

    async fn is_told_vitals(&self, vitals: Value) {
        let what = vitals.to_string();
        eventually(&what, async || self.vitals().last() == Some(&vitals)).await;
    }

    /// Say from now on that the party sees this of the player.
    fn shows_vitals(&self, vitals: Value) {
        let greeting = state_with(party()) + &line(json!({"a1": vitals}));
        self.greet(&greeting);
        self.say(&greeting);
    }
}

type Says = Box<dyn Fn(bool, Option<Vitals>)>;

/// Signed in, and in a party, with a game that says what the test wants.
async fn playing(name: &str, fake: &Fake) -> (App, [Device; 2], Says) {
    let app = App::signed_in_live(name, fake).await;
    let (game, says) = TelemetryService::showing();
    app.community.share(&game);
    let devices = devices(&app, game);
    eventually("connected", async || app.live().await["connected"] == true).await;
    (app, devices, Box::new(says))
}

/// The same while the party is shown a Hammerhead with a health of 90.
async fn sharing(name: &str, fake: &Fake) -> (App, [Device; 2], Says) {
    let (app, devices, says) = playing(name, fake).await;
    says(true, vitals(hammerhead(90)));
    assert_eq!(devices[1].shares(true).await["sharing"], true);
    fake.is_told_vitals(hammerhead(90)).await;
    fake.shows_vitals(hammerhead(90));
    (app, devices, says)
}

#[tokio::test]
async fn vitals_are_sent_only_once_the_player_agrees_and_only_they_are() {
    let fake = Fake::live(&state_with(party())).await;
    let (app, [phone, desktop], says) = playing("vitals-agree", &fake).await;
    says(true, vitals(hammerhead(90)));
    // To share the ship and the place is something else.
    let ship = async |on: bool| app.act("PUT", SHARE, json!({"on": on})).await;
    assert_eq!(ship(true).await["share"]["on"], true);
    sleep(A_WHILE).await;
    assert_eq!(phone.board().await["sharing"], false);
    assert_eq!(fake.seen(SENT), 0);
    ship(false).await;

    let board = desktop.shares(true).await;
    assert_eq!(board["sharing"], true);
    assert_eq!(desktop.board().await["sharing"], true);
    fake.is_told_vitals(hammerhead(90)).await;
    let kept = settings::shares_vitals_as(&app.file);
    assert_eq!(kept, app.community.account());
    assert_eq!(app.live().await["share"]["on"], false);
    assert_eq!(fake.seen(STATUS), 0);

    // At once with the switch, and nothing after that.
    let board = desktop.shares(false).await;
    assert_eq!(board["sharing"], false);
    assert_eq!(fake.vitals().last(), Some(&Value::Null));
    assert_eq!(settings::shares_vitals_as(&app.file), None);
    let sent = fake.vitals().len();
    says(true, vitals(hammerhead(10)));
    sleep(A_WHILE).await;
    assert_eq!(fake.vitals().len(), sent);
}

#[tokio::test]
async fn vitals_are_sent_only_where_they_are_taken() {
    // Without a party, and with a server that knows only squads.
    for (name, party_there) in [("none", json!(null)), ("old", squads(json!(null)))] {
        let fake = Fake::live(&state_with(party_there)).await;
        let name = format!("vitals-{name}");
        let (_app, [_, desktop], says) = playing(&name, &fake).await;
        says(true, vitals(hammerhead(90)));
        desktop.shares(true).await;
        sleep(A_WHILE).await;
        assert_eq!(fake.seen(SENT), 0, "{name}");
        fake.say(&state_with(party()));
        fake.is_told_vitals(hammerhead(90)).await;
    }
}

#[tokio::test]
async fn the_party_is_told_the_last_of_many_changes_and_nothing_twice() {
    let fake = Fake::live(&state_with(party())).await;
    let (_app, _devices, says) = sharing("vitals-burst", &fake).await;
    let (started, before) = (Instant::now(), fake.vitals().len());
    for health in (0..=80).rev() {
        says(true, vitals(hammerhead(health)));
        sleep(Duration::from_millis(5)).await;
    }
    fake.is_told_vitals(hammerhead(0)).await;
    let most = started.elapsed().as_millis() / 100 + 1;
    let sent = fake.vitals().len() - before;
    assert!((2..=most as usize).contains(&sent), "{sent} of {most}");
    fake.shows_vitals(hammerhead(0));
    let sent = fake.vitals().len();
    for _ in 0..10 {
        says(true, vitals(hammerhead(0)));
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(fake.vitals().len(), sent);
    // The game is closed, or its connection paused.
    says(true, None);
    fake.is_told_vitals(Value::Null).await;
}

#[tokio::test]
async fn vitals_that_stay_the_same_are_sent_again_now_and_then() {
    let fake = Fake::live(&state_with(party())).await;
    let (_app, [_, desktop], _says) = sharing("vitals-same", &fake).await;
    let (started, before) = (Instant::now(), fake.vitals().len());
    let repeats = async |count: usize| {
        let again = async || {
            // A stream that says nothing would be opened again, and that is told.
            fake.say("{\"type\":\"ping\"}\n");
            fake.vitals().len() >= before + count
        };
        eventually("again", again).await;
        let least = VITALS_AGAIN * count as u32 - A_WHILE;
        let waited = started.elapsed();
        assert!((least..least + A_WHILE * 2).contains(&waited), "{waited:?}");
    };
    repeats(1).await;
    // Also if the server has forgotten them meanwhile.
    fake.shows_vitals(Value::Null);
    repeats(2).await;
    assert_eq!(fake.opened(), 1);
    assert!(fake.vitals().iter().all(|it| *it == hammerhead(90)));
    desktop.shares(false).await;
    let sent = fake.vitals().len();
    sleep(VITALS_AGAIN + A_WHILE).await;
    assert_eq!(fake.vitals().len(), sent);
}

#[tokio::test]
async fn new_vitals_get_there_soon_after_a_disturbance() {
    let fake = Fake::live(&state_with(party())).await;
    let (_app, _devices, says) = sharing("vitals-trouble", &fake).await;
    for (health, count) in [(80, 14), (70, 3)] {
        let before = fake.seen(SENT);
        if count > 10 {
            fake.script().live.vitals = Some(Fault::Status(502, "gone"));
        } else {
            fake.fault(Some(Fault::Silent));
        }
        says(true, vitals(hammerhead(health)));
        let tries = async || {
            // The stream itself is fine.
            fake.say("{\"type\":\"ping\"}\n");
            fake.seen(SENT) >= before + count
        };
        eventually(&format!("{count} tries"), tries).await;
        fake.script().live.vitals = None;
        fake.fault(None);
        let started = Instant::now();
        let sent = fake.vitals().len();
        eventually("sent", async || fake.vitals().len() > sent).await;
        let longest = VITALS_PATIENCE + VITALS_LONGEST + A_WHILE;
        assert!(started.elapsed() < longest, "{:?}", started.elapsed());
        assert_eq!(fake.vitals().last(), Some(&hammerhead(health)));
    }
}

#[tokio::test]
async fn vitals_do_not_need_a_connection_each() {
    let fake = Fake::live(&state_with(party())).await;
    let (app, _devices, says) = sharing("vitals-line", &fake).await;
    let count = || {
        let script = fake.script();
        let others = script.seen.iter().filter(|it| !it.starts_with(SENT));
        (others.count(), script.connections)
    };
    let (sent, (others, opened)) = (fake.vitals().len(), count());
    for health in 0..20 {
        says(true, vitals(hammerhead(health)));
        fake.is_told_vitals(hammerhead(health)).await;
    }
    let sent = fake.vitals().len() - sent;
    let (others, opened) = (count().0 - others, count().1 - opened);
    // Whatever else the app asks meanwhile may open one each, and the more of
    // that there is, the slower this computer is.
    assert!(
        sent >= 20 && opened <= others + sent / 3,
        "{opened} for {sent} and {others} others"
    );

    // It ends with the stream, after a sleep for example, and with the sign-in.
    let line = &app.community.0.line;
    // It isn't there while the last answer is still on its way.
    eventually("open again", async || line.is_open()).await;
    fake.fault(Some(Fault::Busy(300)));
    fake.hang_up();
    eventually("lost", async || app.live().await["connected"] == false).await;
    sleep(A_WHILE).await;
    assert!(!line.is_open());
    fake.fault(None);
    let (app, _devices, says) = sharing("vitals-line-out", &fake).await;
    says(true, vitals(hammerhead(1)));
    let line = &app.community.0.line;
    eventually("open", async || line.is_open()).await;
    let out = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", out).await;
    sleep(A_WHILE).await;
    assert!(!line.is_open());
}

#[tokio::test]
async fn a_phone_can_only_switch_it_off() {
    let fake = Fake::live(&state_with(party())).await;
    let (app, [phone, desktop], says) = playing("vitals-phone", &fake).await;
    says(true, vitals(hammerhead(90)));
    let refused = async || {
        let (status, answer) = phone.send("PUT", SHARING, r#"{"on": true}"#).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(answer["code"], "only_on_computer");
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .contains("on your computer")
        );
    };
    refused().await;
    assert_eq!(desktop.board().await["sharing"], false);
    assert_eq!(settings::shares_vitals_as(&app.file), None);
    desktop.shares(true).await;
    fake.is_told_vitals(hammerhead(90)).await;
    phone.shares(false).await;
    assert_eq!(fake.vitals().last(), Some(&Value::Null));
    refused().await;
    assert_eq!(settings::shares_vitals_as(&app.file), None);
}

#[tokio::test]
async fn whoever_could_not_stop_sharing_vitals_is_told_so() {
    let fake = Fake::live(&state_with(party())).await;
    let (app, [phone, desktop], _says) = sharing("vitals-stuck", &fake).await;
    fake.script().live.vitals = Some(Fault::Status(500, "oops"));
    let body = json!({"on": false}).to_string();
    let (status, answer) = phone.send("PUT", SHARING, &body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let truth = "Your party may still see your live status for up to 3 more minutes.";
    let problem = answer["error"].as_str().unwrap();
    assert!(problem.starts_with("Sharing is off now. ") && problem.ends_with(truth));
    assert_eq!(answer["code"], "unfinished");
    assert_eq!(phone.board().await["sharing"], false);
    // Without a stream, the server gives up on this device.
    let closed = async || {
        // It isn't silence that ends it.
        fake.say("{\"type\":\"ping\"}\n");
        fake.open_streams() == 0
    };
    eventually("closed", closed).await;
    fake.script().live.vitals = None;
    eventually("back", async || app.live().await["connected"] == true).await;

    desktop.shares(true).await;
    fake.is_told_vitals(hammerhead(90)).await;
    fake.fault(Some(Fault::Status(502, "gone")));
    let out = json!({"everywhere": false});
    let out = app.act("POST", "/api/community/sign-out", out).await;
    assert!(out["message"].as_str().unwrap().ends_with(truth));
}

#[tokio::test]
async fn closing_the_app_takes_the_vitals_back_and_so_does_the_next_start() {
    let fake = Fake::live(&state_with(party())).await;
    let (app, _devices, says) = sharing("vitals-close", &fake).await;
    app.community.close().await;
    says(true, vitals(hammerhead(5)));
    sleep(A_WHILE).await;
    assert_eq!(fake.vitals().last(), Some(&Value::Null));
    assert!(settings::shares_vitals_as(&app.file).is_some());

    // After a crash, the server may still show what was sent before.
    let sent = fake.vitals().len();
    let (_app, _devices, _says) = playing("vitals-crash", &fake).await;
    eventually("taken back", async || fake.vitals().len() > sent).await;
    assert_eq!(fake.vitals().last(), Some(&Value::Null));
}

#[tokio::test]
async fn nobody_agrees_without_an_account() {
    let app = App::new("vitals-nobody");
    let [_, desktop] = devices(&app, TelemetryService::disconnected());
    let (status, answer) = desktop.send("PUT", SHARING, r#"{"on": true}"#).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(answer["code"], "signed_out");
}

/// What the board shows of each member.
async fn shown(device: &Device) -> [Value; 2] {
    let board = device.board().await;
    [0, 1].map(|at| board["party"]["members"][at]["vitals"].clone())
}

#[tokio::test]
async fn the_board_shows_the_vitals_of_the_others() {
    let nothing = || Value::Null;
    let greeting = state_with(party()) + &line(json!({"a2": hammerhead(70), "a9": hammerhead(1)}));
    let fake = Fake::live(&greeting).await;
    let (app, [phone, _], says) = playing("vitals-others", &fake).await;
    let becomes = async |expected: [Value; 2]| {
        let what = format!("{expected:?}");
        eventually(&what, async || shown(&phone).await == expected).await;
    };
    becomes([nothing(), hammerhead(70)]).await;
    // Only what has changed is said. Another state changes nothing about it.
    fake.say(&line(json!({"a1": hammerhead(20)})));
    becomes([hammerhead(20), hammerhead(70)]).await;
    let renamed = async |code: &str| {
        let mut party = party();
        party["code"] = code.into();
        fake.say(&state_with(party));
        let is_known = async || app.live().await["party"]["code"] == code;
        eventually(code, is_known).await;
    };
    renamed("ABC234").await;
    assert_eq!(shown(&phone).await, [hammerhead(20), hammerhead(70)]);
    fake.say(&line(json!({"a2": hammerhead(60)})));
    becomes([hammerhead(20), hammerhead(60)]).await;
    // The game here knows better how the player is doing.
    says(true, vitals(hammerhead(33)));
    becomes([hammerhead(33), hammerhead(60)]).await;
    says(true, None);
    fake.say(&line(json!({"a1": null})));
    becomes([nothing(), hammerhead(60)]).await;
    // As a server leaves out what isn't known, and what no app sends.
    let bare = json!({"player": {"condition": "down\u{7}"}});
    fake.say(&line(json!({"a2": bare})));
    becomes([nothing(), nothing()]).await;
    let bare = json!({"vehicle": {"name": "Sh\u{202e}ip", "class": ""}});
    fake.say(&line(json!({"a2": bare})));
    eventually("cleaned", async || {
        let ship = shown(&phone).await[1]["vehicle"].clone();
        ship["name"] == "Ship" && ship.get("health") == Some(&Value::Null)
    })
    .await;

    // The server says only what has changed since it last said something of
    // somebody, even if the player has left the party and is back.
    let last = shown(&phone).await;
    fake.say(&state_with(json!(null)));
    eventually("left", async || phone.board().await["party"].is_null()).await;
    renamed("XYZ789").await;
    assert_eq!(shown(&phone).await, last);

    // Without a connection it would soon be wrong.
    fake.say(&line(json!({"a2": hammerhead(50)})));
    becomes([nothing(), hammerhead(50)]).await;
    fake.fault(Some(Fault::Status(502, "gone")));
    fake.hang_up();
    eventually("lost", async || app.live().await["connected"] == false).await;
    assert_eq!(shown(&phone).await, [nothing(), nothing()]);
    assert!(phone.board().await["party"].is_object());
}
