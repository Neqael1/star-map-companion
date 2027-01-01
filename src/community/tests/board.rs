//! The status board, and the card that the player shows their party.

use super::live::{eventually, state_with};
use super::*;
use crate::{
    telemetry::SHARED_TELEMETRY,
    vitals::{Player, Vitals},
};
use serde_json::from_value;

const BOARD: &str = "/api/board";
const CARD: &str = "/api/board/card";
pub const SHARING: &str = "/api/board/sharing";
const SENT: &str = "PUT /v1/live/card";

/// Long enough for whatever shouldn't happen.
const A_WHILE: Duration = Duration::from_millis(300);

fn healthy(health: u8) -> Option<Vitals> {
    let player = json!({"health": health, "condition": "up"});
    let player: Player = from_value(player).unwrap();
    Some(Vitals {
        vehicle: None,
        player: Some(player),
    })
}

/// A party of three on a server that takes cards. Mira is the player.
fn party(own: Value, others: Value) -> Value {
    json!({"code": "7KQ2MX", "leader": "a2", "cards": true,
    "squads": [{"id": "s1", "name": "Alpha", "lead": "a2"}],
    "members": [
        {"id": "a1", "name": "Mira", "online": true, "squad": null, "status": null, "card": own},
        {"id": "a2", "name": "Bo", "online": true, "squad": "s1", "status": null, "card": others},
        {"id": "a3", "name": "Ada", "online": false, "squad": null, "status": null},
    ]})
}

fn gladius(state: Value) -> Value {
    json!({"ship": {"id": "aegis-gladius", "name": "Aegis Gladius"}, "state": state})
}

/// A device of the player, which sees the board.
pub struct Device(Router);

impl Device {
    pub async fn send(&self, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, HOST)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_owned()))
            .unwrap();
        let answer = self.0.clone().oneshot(request).await.unwrap();
        let status = answer.status();
        let body = answer.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    pub async fn board(&self) -> Value {
        let (status, board) = self.send("GET", BOARD, "").await;
        assert_eq!(status, StatusCode::OK);
        board
    }

    async fn after(&self, board: &Value) -> Value {
        let path = format!("{BOARD}?after={}", board["revision"]);
        self.send("GET", &path, "").await.1
    }

    #[cfg(feature = "shared-telemetry")]
    pub async fn shares(&self, on: bool) -> Value {
        let body = json!({"on": on}).to_string();
        let (status, board) = self.send("PUT", SHARING, &body).await;
        assert_eq!(status, StatusCode::OK, "{board}");
        board
    }

    async fn show(&self, card: &Value) -> Value {
        let (status, board) = self.send("PUT", CARD, &card.to_string()).await;
        assert_eq!(status, StatusCode::OK, "{board}");
        board
    }

    async fn refused(&self, body: &str) -> String {
        let (status, answer) = self.send("PUT", CARD, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert!(!answer["error"].as_str().unwrap().is_empty());
        answer["code"].as_str().unwrap().to_owned()
    }
}

/// The player's phone and computer.
pub fn devices(app: &App, game: TelemetryService) -> [Device; 2] {
    let (phone, desktop) = in_front_of(&app.community, game);
    [Device(phone), Device(desktop)]
}

impl App {
    /// Signed in, once the party is known.
    async fn with_board(name: &str, fake: &Fake) -> (Self, [Device; 2]) {
        let app = Self::signed_in_live(name, fake).await;
        let devices = devices(&app, TelemetryService::disconnected());
        let is_there = async || devices[0].board().await["party"].is_object();
        eventually("party", is_there).await;
        (app, devices)
    }
}

impl Fake {
    /// Every card it was sent, in order.
    fn cards(&self) -> Vec<Value> {
        let script = self.script();
        let sent = script.sent.iter().filter(|(line, _)| line == SENT);
        sent.map(|(_, body)| body["card"].clone()).collect()
    }
}

#[tokio::test]
async fn the_board_shows_the_player_without_any_community() {
    let app = App::new("board-alone");
    let (game, says) = TelemetryService::showing();
    for device in &devices(&app, game) {
        says(false, None);
        let off = device.board().await;
        let mut expected = json!({"revision": off["revision"], "game": "off", "me": null,
            "community": "none", "party": null, "card": null, "shared_telemetry": SHARED_TELEMETRY});
        if SHARED_TELEMETRY {
            expected["sharing"] = false.into();
        }
        assert_eq!(off, expected);
        assert_eq!(device.board().await, off, "nothing is new");
        says(true, None);
        let waiting = device.board().await;
        assert_eq!(waiting["game"], "waiting");
        assert!(waiting["revision"].as_u64() > off["revision"].as_u64());
        says(true, healthy(80));
        let live = device.board().await;
        assert_eq!(live["game"], "live");
        let player = json!({"health": 80, "oxygen": null, "hunger": null, "thirst": null,
            "condition": "up", "seat": null});
        assert_eq!(live["me"], json!({"vehicle": null, "player": player}));
    }
}

#[tokio::test]
async fn whoever_knows_the_board_is_answered_once_it_is_another_one() {
    let app = App::new("board-wait");
    let (game, says) = TelemetryService::showing();
    says(true, healthy(80));
    let [phone, desktop] = devices(&app, game);
    let known = phone.board().await;
    // From before the app was started again, or without a number.
    for path in ["?after=5", "?after=99999999999999", ""] {
        let path = format!("{BOARD}{path}");
        let asking = phone.send("GET", &path, "");
        let answer = timeout(Duration::from_secs(5), asking).await;
        assert_eq!(answer.expect("at once").1, known);
    }
    let saying = async {
        sleep(A_WHILE).await;
        says(true, healthy(80)); // Nothing new.
        sleep(A_WHILE).await;
        says(true, healthy(70));
    };
    let started = Instant::now();
    let (one, other, ()) = tokio::join!(phone.after(&known), desktop.after(&known), saying);
    assert!(started.elapsed() >= A_WHILE * 2);
    assert_eq!(one, other, "all devices see the same");
    assert_eq!(one["me"]["player"]["health"], 70);
    assert_eq!(
        one["revision"].as_u64(),
        known["revision"].as_u64().map(|it| it + 1)
    );
}

#[tokio::test]
async fn waiting_ends_with_a_change_after_a_while_and_with_the_app() {
    let (game, says) = TelemetryService::showing();
    says(true, None);
    let board = Board::new(&game, &Community::none());
    let device = Device(board.routes(crate::feedback::Side::Computer).with_state(()));
    let known = device.board().await;
    tokio::time::pause();
    let started = Instant::now();
    let answer = timeout(Duration::from_secs(60), device.after(&known)).await;
    assert_eq!(answer.expect("an end"), known);
    assert_eq!(started.elapsed().as_secs(), 5);
    let closing = async {
        sleep(Duration::from_secs(1)).await;
        board.close();
    };
    let started = Instant::now();
    let (answer, ()) = tokio::join!(device.after(&known), closing);
    assert_eq!(answer, known);
    assert_eq!(started.elapsed().as_secs(), 1);

    // It is told of a change, and doesn't have to look for it.
    let board = Board::new(&game, &Community::none());
    let device = Device(board.routes(crate::feedback::Side::Computer).with_state(()));
    let mut known = device.board().await;
    for (enabled, vitals, expected) in [
        (true, healthy(5), "live"),
        (true, None, "waiting"),
        (false, None, "off"),
    ] {
        let changing = async {
            sleep(Duration::from_millis(500)).await;
            says(enabled, vitals);
        };
        let started = Instant::now();
        let (answer, ()) = tokio::join!(device.after(&known), changing);
        assert_eq!(answer["game"], expected);
        assert_eq!(started.elapsed().as_millis(), 500);
        known = answer;
    }
}

#[tokio::test]
async fn the_board_shows_the_party_and_what_its_members_say() {
    let mut card = gladius(json!("need-help"));
    card["at"] = 1_700_000_000.into();
    let fake = Fake::live(&state_with(party(json!(null), card.clone()))).await;
    let (_app, [phone, desktop]) = App::with_board("board-party", &fake).await;
    let board = phone.board().await;
    let member = |id: &str, name: &str, online: bool, squad: Value, card: Value| {
        json!({"id": id, "name": name, "online": online, "me": id == "a1", "leader": id == "a2",
            "squad": squad, "card": card, "vitals": null})
    };
    let expected = json!({"cards": true, "squads": [{"id": "s1", "name": "Alpha"}], "members": [
        member("a1", "Mira", true, json!(null), json!(null)),
        member("a2", "Bo", true, json!("s1"), card.clone()),
        member("a3", "Ada", false, json!(null), json!(null)),
    ]});
    assert_eq!(board["party"], expected);
    assert_eq!(board["card"], Value::Null);
    assert_eq!(desktop.board().await, board);

    // Another state, which the page may not know, and the player's own card.
    card["state"] = json!("made-up");
    let own = json!({"ship": null, "state": "ready", "at": 5});
    fake.say(&state_with(party(own.clone(), card)));
    let next = phone.after(&board).await;
    assert_eq!(next["party"]["members"][1]["card"]["state"], "made-up");
    assert_eq!(next["card"], own);
    assert_eq!(next["party"]["members"][0]["card"], own);

    // Each change is told, and not only found when somebody looks for it.
    let started = Instant::now();
    let mut board = next;
    for at in 6..16 {
        let own = json!({"ship": null, "state": "ready", "at": at});
        fake.say(&state_with(party(own.clone(), json!(null))));
        board = phone.after(&board).await;
        assert_eq!(board["card"], own);
    }
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_card_that_makes_no_sense_is_left_out_and_nothing_else() {
    let ship = json!({"id": "x", "name": "Ship"});
    let long = "x".repeat(200);
    for (card, expected) in [
        (json!("nonsense"), Value::Null),
        (json!({"ship": 5, "state": "ready"}), Value::Null),
        (json!({"ship": null, "state": null, "at": 5}), Value::Null),
        (json!({"state": "../x", "at": 5}), Value::Null),
        (
            json!({"ship": ship, "state": "No state", "at": 5}),
            json!({"ship": ship, "state": null, "at": 5}),
        ),
        (
            json!({"ship": {"id": "a b", "name": "x"}, "state": "ready"}),
            json!({"ship": null, "state": "ready", "at": null}),
        ),
        (
            json!({"ship": {"id": "x", "name": " \u{202e}"}, "state": "ready", "at": 1u64 << 60}),
            json!({"ship": null, "state": "ready", "at": null}),
        ),
        (
            json!({"ship": {"id": "x", "name": format!("\u{202e}{long}")}, "at": 5}),
            json!({"ship": {"id": "x", "name": long[..80]}, "state": null, "at": 5}),
        ),
    ] {
        let what = card.to_string();
        let fake = Fake::live(&state_with(party(json!(null), card))).await;
        let (_app, [phone, _]) = App::with_board("board-nonsense", &fake).await;
        let board = phone.board().await;
        assert_eq!(board["party"]["members"][1]["card"], expected, "{what}");
        assert_eq!(board["party"]["members"][2]["name"], "Ada");
    }
}

#[tokio::test]
async fn a_card_is_sent_as_chosen_and_on_the_board_at_once() {
    let fake = Fake::live(&state_with(party(json!(null), json!(null)))).await;
    let (_app, devices) = App::with_board("board-card", &fake).await;
    let mut sent = Vec::new();
    for device in &devices {
        let before = device.board().await;
        let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let card = gladius(json!("need-help"));
        let answer = device.show(&card).await;
        assert!(answer["revision"].as_u64() > before["revision"].as_u64());
        // Without a word of the server on its stream.
        assert_eq!(device.after(&before).await, answer);
        assert_eq!(answer["card"], answer["party"]["members"][0]["card"]);
        let at = answer["card"]["at"].as_u64().unwrap();
        assert!((started.as_secs()..=started.as_secs() + 60).contains(&at));
        assert_eq!(answer["card"]["ship"], card["ship"]);

        // The state is still from the same time, as the server says it.
        let mut known = answer["card"].clone();
        known["at"] = 7.into();
        fake.say(&state_with(party(known.clone(), json!(null))));
        eventually("said", async || device.board().await["card"] == known).await;
        let on_foot = json!({"ship": null, "state": "need-help"});
        let answer = device.show(&on_foot).await;
        assert_eq!(
            answer["card"],
            json!({"ship": null, "state": "need-help", "at": 7})
        );
        let ready = json!({"ship": null, "state": "ready"});
        let answer = device.show(&ready).await;
        assert!(answer["card"]["at"].as_u64().unwrap() > 7);
        // Nothing at all is no card.
        let none = json!({"ship": null, "state": null});
        assert_eq!(device.show(&none).await["card"], Value::Null);
        sent.extend([card, on_foot, ready, Value::Null]);
        assert_eq!(fake.cards(), sent);
    }
}

fn cutter(state: Value) -> Value {
    json!({"ship": {"id": "cutter", "name": "Drake Cutter"}, "state": state})
}

#[tokio::test]
async fn only_what_is_named_changes_on_a_card() {
    let mut own = gladius(json!("ready"));
    own["at"] = 7.into();
    let fake = Fake::live(&state_with(party(own, json!(null)))).await;
    let (_app, [phone, desktop]) = App::with_board("board-named", &fake).await;
    let ship = cutter(json!(null))["ship"].take();
    let answer = phone.show(&json!({"ship": ship})).await;
    assert_eq!(answer["card"]["at"], 7, "the state is as old as it was");
    desktop.show(&json!({"state": "need-help"})).await;
    phone.show(&json!({"ship": null})).await;
    phone.show(&json!({"ship": ship})).await;
    desktop.show(&json!({"state": null})).await;
    desktop.show(&json!({"ship": null})).await;
    let sent = [
        cutter(json!("ready")),
        cutter(json!("need-help")),
        json!({"ship": null, "state": "need-help"}),
        cutter(json!("need-help")),
        cutter(json!(null)),
        Value::Null,
    ];
    assert_eq!(fake.cards(), sent);
}

/// The player picks a ship on one device and presses a state on the other.
#[tokio::test]
async fn two_devices_change_a_card_at_once_without_losing_anything() {
    let fake = Fake::live(&state_with(party(json!(null), json!(null)))).await;
    let (_app, [phone, desktop]) = App::with_board("board-both", &fake).await;
    let ship = json!({"ship": cutter(json!(null))["ship"]});
    let ready = json!({"state": "ready"});
    let hold = Arc::new(Notify::new());
    fake.script().hold = Some(hold.clone());
    let between = async {
        eventually("asked", async || fake.seen(SENT) == 1).await;
        // The other one waits for it, and isn't sent with half of the card.
        sleep(A_WHILE).await;
        assert_eq!(fake.seen(SENT), 1);
        fake.script().hold = None;
        hold.notify_waiters();
    };
    let (first, second, ()) = tokio::join!(phone.show(&ship), desktop.show(&ready), between);
    let cards = fake.cards();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[1], cutter(json!("ready")));
    let is_whole = |board: &Value| {
        board["card"]["ship"]["id"] == "cutter" && board["card"]["state"] == "ready"
    };
    assert!(is_whole(&first) || is_whole(&second));
    assert!(is_whole(&phone.board().await));

    // One that is refused changes nothing for the next.
    fake.script().live.card = Some((500, "oops"));
    assert_eq!(phone.refused(r#"{"ship": null}"#).await, "unreachable");
    fake.script().live.card = None;
    desktop.show(&json!({"state": "damaged"})).await;
    assert_eq!(fake.cards().last(), Some(&cutter(json!("damaged"))));
}

/// What the server says over its stream can be from before the last change, but
/// not for long, and not once it has said the change.
#[tokio::test]
async fn old_news_does_not_undo_a_card() {
    let own = |card: Value| state_with(party(card, json!(null)));
    let fake = Fake::live(&own(json!(null))).await;
    let (_app, [phone, desktop]) = App::with_board("board-stale", &fake).await;
    let is_on_board = async |ship: Value, state: Value| {
        eventually("said", async || {
            let card = &phone.board().await["card"];
            card["ship"]["id"] == ship && card["state"] == state
        })
        .await;
    };
    phone.show(&gladius(json!(null))).await;
    phone.show(&cutter(json!(null))).await;
    fake.say(&own(gladius(json!(null))));
    is_on_board(json!("aegis-gladius"), json!(null)).await;
    desktop.show(&json!({"state": "ready"})).await;
    assert_eq!(fake.cards().last(), Some(&cutter(json!("ready"))));

    // Now it is said, so what follows is from another computer.
    fake.say(&own(cutter(json!("ready"))));
    is_on_board(json!("cutter"), json!("ready")).await;
    fake.say(&own(gladius(json!("ready"))));
    is_on_board(json!("aegis-gladius"), json!("ready")).await;
    desktop.show(&json!({"state": "damaged"})).await;
    assert_eq!(fake.cards().last(), Some(&gladius(json!("damaged"))));

    // It never says this one, which has been overtaken.
    fake.say(&own(cutter(json!("ready"))));
    is_on_board(json!("cutter"), json!("ready")).await;
    sleep(super::super::live::SAID_WITHIN).await;
    desktop.show(&json!({"state": "need-help"})).await;
    assert_eq!(fake.cards().last(), Some(&cutter(json!("need-help"))));

    // A card is only for the party it was made in.
    fake.say(&state_with(json!(null)));
    eventually("left", async || phone.board().await["party"].is_null()).await;
    fake.say(&own(json!(null)));
    eventually("back", async || phone.board().await["party"].is_object()).await;
    desktop.show(&json!({"state": "ready"})).await;
    let ready = json!({"ship": null, "state": "ready"});
    assert_eq!(fake.cards().last(), Some(&ready));
}

#[tokio::test]
async fn a_card_does_not_come_along_into_another_party() {
    let mut first = party(json!(null), json!(null));
    first["code"] = json!("ABC234");
    let fake = Fake::live(&state_with(first)).await;
    let (app, [phone, _]) = App::with_board("board-joined", &fake).await;
    phone.show(&gladius(json!("ready"))).await;
    let code = json!({"code": "7KQ2MX"});
    app.act("POST", "/api/community/party/join", code).await;
    fake.say(&state_with(party(json!(null), json!(null))));
    eventually("joined", async || {
        phone.board().await["party"]["cards"] == true
    })
    .await;
    phone.show(&json!({"state": "damaged"})).await;
    let damaged = json!({"ship": null, "state": "damaged"});
    assert_eq!(fake.cards().last(), Some(&damaged));
}

#[tokio::test]
async fn a_card_waits_for_the_first_news_so_that_nothing_of_it_is_lost() {
    let fake = Fake::live(&state_with(party(gladius(json!(null)), json!(null)))).await;
    let (app, [phone, _]) = App::with_board("board-first", &fake).await;
    *app.community.0.live.last() = None;
    assert_eq!(phone.refused(r#"{"state": "ready"}"#).await, "unreachable");
    assert_eq!(fake.seen(SENT), 0);
}

#[tokio::test]
async fn a_state_from_before_the_card_does_not_hide_it() {
    let fake = Fake::live(&state_with(party(json!(null), json!(null)))).await;
    let (app, [phone, _]) = App::with_board("board-late", &fake).await;
    let hold = Arc::new(Notify::new());
    fake.script().hold = Some(hold.clone());
    let between = async {
        eventually("asked", async || fake.seen(SENT) == 1).await;
        let mut other = party(json!(null), json!(null));
        other["code"] = json!("ABC234");
        fake.say(&state_with(other));
        eventually("came", async || {
            app.live().await["party"]["code"] == "ABC234"
        })
        .await;
        fake.script().hold = None;
        hold.notify_waiters();
    };
    let ready = json!({"ship": null, "state": "ready"});
    let (answer, ()) = tokio::join!(phone.show(&ready), between);
    assert_eq!(answer["card"]["state"], "ready");
}

#[tokio::test]
async fn nothing_but_a_choice_makes_a_card() {
    let fake = Fake::live(&state_with(party(json!(null), json!(null)))).await;
    let app = App::signed_in_live("board-choice", &fake).await;
    let (game, says) = TelemetryService::showing();
    let [phone, _] = devices(&app, game);
    says(true, healthy(80));
    eventually("party", async || phone.board().await["party"].is_object()).await;
    says(true, healthy(5));
    sleep(A_WHILE).await;
    let board = phone.board().await;
    assert_eq!(board["me"]["player"]["health"], 5);
    assert_eq!(board["card"], Value::Null);
    assert_eq!(fake.cards().len(), 0);
}

#[tokio::test]
async fn a_card_that_can_not_be_shown_is_refused_with_the_reason() {
    let ready = json!({"ship": null, "state": "ready"}).to_string();
    let app = App::new("board-nobody");
    for device in devices(&app, TelemetryService::disconnected()) {
        assert_eq!(device.refused(&ready).await, "signed_out");
    }
    let fake = Fake::live(&state_with(party(json!(null), json!(null)))).await;
    let (_app, [phone, _]) = App::with_board("board-refused", &fake).await;
    let ship = |id: &str, name: &str| json!({"ship": {"id": id, "name": name}, "state": null});
    for body in [
        String::new(),
        "{".into(),
        "null".into(),
        "[]".into(),
        "{}".into(),
        json!({"card": null, "status": "ready"}).to_string(),
        json!({"state": 5}).to_string(),
        json!({"ship": "cutter"}).to_string(),
        json!({"ship": {"id": "cutter"}, "state": "ready"}).to_string(),
        json!({"ship": null, "state": "Need help"}).to_string(),
        json!({"ship": null, "state": ""}).to_string(),
        json!({"ship": null, "state": "x".repeat(65)}).to_string(),
        ship("", "x").to_string(),
        ship("../me", "x").to_string(),
        ship("x", " \u{202e}").to_string(),
    ] {
        assert_eq!(phone.refused(&body).await, "bad_request", "{body}");
    }
    let huge = format!("{{\"ship\": null, \"state\": \"{}\"}}", "x".repeat(5_000));
    let (status, _) = phone.send("PUT", CARD, &huge).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(fake.cards().len(), 0);

    let mine = phone.show(&gladius(json!("ready"))).await["card"].clone();
    for (status, body, code) in [
        (409, r#"{"error": "no_party", "message": "x"}"#, "no_party"),
        (500, "oops", "unreachable"),
        (
            404,
            r#"{"error": "not_found", "message": "x"}"#,
            "unsupported",
        ),
    ] {
        fake.script().live.card = Some((status, body));
        assert_eq!(phone.refused(&ready).await, code);
        // The others still see the one before.
        assert_eq!(phone.board().await["card"], mine);
    }
}

#[tokio::test]
async fn a_server_without_cards_is_not_asked() {
    let mut old = party(json!(null), json!(null));
    old.as_object_mut().unwrap().remove("cards");
    let fake = Fake::live(&state_with(old)).await;
    let (_app, [phone, _]) = App::with_board("board-old", &fake).await;
    assert_eq!(phone.board().await["party"]["cards"], false);
    let code = phone.refused(&gladius(json!(null)).to_string()).await;
    assert_eq!(code, "unsupported");
    assert_eq!(fake.seen(SENT), 0);
}

#[tokio::test]
async fn the_board_tells_why_it_has_no_party() {
    let fake = Fake::live(&state_with(json!(null))).await;
    let app = App::new("board-contact");
    app.community.start();
    let [phone, _] = devices(&app, TelemetryService::disconnected());
    let becomes = async |contact: &str| {
        eventually(contact, async || {
            phone.board().await["community"] == contact
        })
        .await;
    };
    let before = phone.board().await;
    assert_eq!(before["community"], "none");
    // The server says nothing on its stream so far.
    fake.script().live.greeting.clear();
    app.sign_in(&fake).await;
    let connecting = phone.board().await;
    assert_eq!(connecting["community"], "connecting");
    assert!(connecting["revision"].as_u64() > before["revision"].as_u64());
    eventually("stream", async || fake.seen("GET /v1/live") > 0).await;
    sleep(A_WHILE).await;
    assert_eq!(phone.board().await["community"], "connecting");

    fake.say(&state_with(json!(null)));
    becomes("connected").await;
    let connected = phone.board().await;
    assert_eq!(connected["party"], Value::Null, "there is none");
    // Whoever waits is told at once that this isn't known any more.
    fake.fault(Some(Fault::Busy(300)));
    let started = Instant::now();
    let (lost, ()) = tokio::join!(phone.after(&connected), async { fake.hang_up() });
    assert_eq!(lost["community"], "lost");
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(lost["revision"].as_u64() > connected["revision"].as_u64());

    // Also if the news isn't kept, as with a server that has no stream any more.
    *app.community.0.live.last() = None;
    assert_eq!(phone.board().await["community"], "lost");
    let out = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", out).await;
    becomes("none").await;
    // What was heard was for the one who has signed out.
    fake.fault(None);
    app.sign_in(&fake).await;
    assert_eq!(phone.board().await["community"], "connecting");
}

#[tokio::test]
async fn a_party_that_is_not_shown_any_more_leaves_the_board() {
    let fake = Fake::live(&state_with(party(json!(null), json!(null)))).await;
    let (app, [phone, _]) = App::with_board("board-lost", &fake).await;
    // It isn't tried again while this test goes on, which would tell the board.
    fake.fault(Some(Fault::Busy(300)));
    fake.hang_up();
    eventually("lost", async || fake.seen("GET /v1/live") == 2).await;
    sleep(A_WHILE).await;
    let known = phone.board().await;
    assert!(known["party"].is_object(), "it may be back in a moment");
    assert_eq!(known["community"], "lost");
    let waiting = async {
        sleep(A_WHILE).await;
        // Nobody says when that has been too long.
        let mut last = app.community.0.live.last();
        last.as_mut().unwrap().lost = Instant::now().checked_sub(super::super::live::KEPT);
    };
    let started = Instant::now();
    let (board, ()) = tokio::join!(phone.after(&known), waiting);
    assert_eq!(board["party"], Value::Null);
    assert_eq!(
        board["community"], "lost",
        "which doesn't mean that there is none"
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "before it gives up"
    );

    // And at once when the player signs out.
    fake.fault(None);
    let (app, [phone, _]) = App::with_board("board-out", &fake).await;
    let known = phone.board().await;
    let out = json!({"everywhere": false});
    app.act("POST", "/api/community/sign-out", out).await;
    assert_eq!(phone.after(&known).await["party"], Value::Null);
}

#[cfg(not(feature = "shared-telemetry"))]
#[tokio::test]
async fn vitals_are_neither_sent_nor_shown_whatever_was_chosen_before() {
    use crate::community::share::VITALS_PAUSED;
    let mut party = party(json!(null), json!(null));
    party["vitals"] = true.into();
    let others = json!({"type": "vitals", "members": {"a1": healthy(9), "a2": healthy(9)}});
    let fake = Fake::live(&format!("{}{others}\n", state_with(party))).await;
    let mut app = App::new("board-paused");
    app.sign_in(&fake).await;
    settings::set_shares_vitals_as(&app.file, app.community.account()).unwrap();
    app.restart();
    assert_eq!(settings::shares_vitals_as(&app.file), None);
    app.community.start();
    let (game, says) = TelemetryService::showing();
    app.community.share(&game);
    says(true, healthy(80));
    for device in &devices(&app, game) {
        eventually("party", async || device.board().await["party"].is_object()).await;
        let (status, answer) = device.send("PUT", SHARING, r#"{"on": true}"#).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(answer, json!({"error": VITALS_PAUSED, "code": "paused"}));
        let (status, _) = device.send("PUT", SHARING, r#"{"on": false}"#).await;
        assert_eq!(status, StatusCode::OK);
        sleep(A_WHILE).await;
        let board = device.board().await;
        assert_eq!(board["shared_telemetry"], false);
        assert_eq!(board.get("sharing"), None);
        assert_eq!(board["me"]["player"]["health"], 80);
        for member in board["party"]["members"].as_array().unwrap() {
            assert_eq!(member["vitals"], Value::Null);
        }
    }
    assert_eq!(settings::shares_vitals_as(&app.file), None);
    assert_eq!(fake.seen("PUT /v1/live/vitals"), 0);
}

#[tokio::test]
async fn other_sites_can_not_change_the_card() {
    let app = App::new("board-sites");
    let (phone, desktop) = phone_and_desktop(&app.community);
    for (router, method, path) in [
        (&phone, "PUT", CARD),
        (&desktop, "PUT", CARD),
        (&phone, "GET", BOARD),
        (&desktop, "GET", BOARD),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, HOST)
            .header("sec-fetch-site", "cross-site")
            .body(Body::empty())
            .unwrap();
        let answer = router.clone().oneshot(request).await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{path}");
    }
}

#[tokio::test]
async fn both_devices_get_the_hulls_and_what_shows_them() {
    let app = App::new("board-hulls");
    for device in devices(&app, TelemetryService::disconnected()) {
        let (status, hulls) = device.send("GET", "/api/hulls", "").await;
        assert_eq!(status, StatusCode::OK);
        let hulls = hulls["hulls"].as_array().unwrap();
        assert!(!hulls.is_empty());
        for hull in hulls {
            let (status, _) = device
                .send("GET", hull["model"].as_str().unwrap(), "")
                .await;
            assert_eq!(status, StatusCode::OK, "{hull}");
        }
        for script in ["board", "board-text", "hulls", "hologram"] {
            let (status, _) = device.send("GET", &format!("/{script}.js"), "").await;
            assert_eq!(status, StatusCode::OK, "{script}");
        }
    }
}
