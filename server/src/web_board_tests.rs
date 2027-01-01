//! What the board of a party shows: the cards that its members choose, and, where
//! that may be shared, how they and what they fly are doing.

use tokio::time::{Instant as Clock, sleep};

use super::{
    live::{GRACE, Person, SECOND, Stream},
    party::{SOON, settled},
    *,
};

const CARD: &str = "/v1/live/card";

fn card(state: Value) -> Value {
    json!({ "ship": { "id": "aegis-gladius", "name": "Aegis Gladius" }, "state": state })
}

/// What the party is shown of the member who is there as the second.
fn second(party: &Value) -> &Value {
    &party["members"][1]["card"]
}

impl Community {
    async fn send_card(&self, person: &Person, card: Value) -> Answer {
        let body = Some(json!({ "card": card }));
        self.api("PUT", CARD, &person.token, body).await
    }

    pub async fn show(&self, person: &Person, card: Value) {
        let answer = self.send_card(person, card).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
        assert_eq!(answer.text, "");
    }

    /// What somebody is told of their party who asks now.
    async fn party_of(&self, person: &Person) -> Value {
        self.watch(person).await.state().await["party"].clone()
    }
}

#[tokio::test]
async fn a_party_sees_the_cards_that_its_members_choose() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let (_connected, code) = community.all_in_a_party(&[ada, bo]).await;
    let mut stream = community.watch(ada).await;
    let party = stream.state().await["party"].clone();
    // How apps know that they can send one.
    assert_eq!(party["cards"], true);
    assert!(
        !party["members"][1]
            .as_object()
            .unwrap()
            .contains_key("card")
    );
    settled(&mut stream).await;

    let started = Clock::now();
    let before = community.app.now() / 1000;
    community.show(bo, card(json!("need-help"))).await;
    let party = stream.state().await["party"].clone();
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    let at = second(&party)["at"].as_u64().unwrap();
    assert!((before..=community.app.now() / 1000).contains(&at), "{at}");
    let expected = json!({
        "id": bo.id, "name": "player1", "online": true, "squad": null, "status": null,
        "card": {
            "ship": { "id": "aegis-gladius", "name": "Aegis Gladius" },
            "state": "need-help", "at": at,
        },
    });
    assert_eq!(party["members"][1], expected);
    // Who joins gets it with the answer.
    let joined = community.join(cy, &code).await.json();
    assert_eq!(joined["members"][1], expected);
    settled(&mut stream).await;

    // With another ship it is still the same state, for as long as before.
    community.skip(60_000);
    let on_foot = json!({ "ship": null, "state": "need-help" });
    community.show(bo, on_foot).await;
    let party = stream.state().await["party"].clone();
    let expected = json!({ "ship": null, "state": "need-help", "at": at });
    assert_eq!(*second(&party), expected);
    community
        .show(bo, json!({ "ship": null, "state": "ready" }))
        .await;
    let party = stream.state().await["party"].clone();
    assert_eq!(second(&party)["state"], "ready");
    assert!(second(&party)["at"].as_u64().unwrap() >= at + 60);

    // Saying nothing is the same as having none.
    for nothing in [Value::Null, json!({ "ship": null, "state": null })] {
        community.show(bo, card(Value::Null)).await;
        let party = stream.state().await["party"].clone();
        assert_eq!(second(&party)["state"], Value::Null);
        community.show(bo, nothing).await;
        let party = stream.state().await["party"].clone();
        assert!(
            !party["members"][1]
                .as_object()
                .unwrap()
                .contains_key("card")
        );
    }
}

#[tokio::test]
async fn nobody_outside_the_party_notices_a_card() {
    let community = Community::new().await;
    let people = community.people(4).await;
    let [ada, bo, cy, di] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di]);
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let mut outside = Vec::new();
    for person in [cy, di] {
        outside.push(community.watch(person).await);
    }
    community.new_party(cy).await;
    for stream in &mut outside {
        settled(stream).await;
    }
    let told = community.app.store().live().changes();
    for state in ["ready", "need-help", "downed"] {
        community.show(bo, card(json!(state))).await;
        sleep(SECOND).await;
    }
    community.show(bo, Value::Null).await;
    assert!(!told.has_changed().unwrap(), "every stream was woken");
    for stream in &mut outside {
        stream.is_quiet(SECOND * 2).await;
    }
}

#[tokio::test]
async fn a_card_stays_and_goes_with_the_place_in_the_party() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo]);
    let (mut connected, mut code) = community.all_in_a_party(&[ada, bo]).await;
    // It needs no connection, and outlasts one that breaks.
    community.show(bo, card(json!("ready"))).await;
    drop(connected.pop());
    let mut stream = community.watch(ada).await;
    let is_offline = |party: &Value| party["members"][1]["online"] == false;
    let party = stream.party_until(is_offline).await;
    assert_eq!(second(&party)["state"], "ready");
    sleep(GRACE).await;
    let _back = community.connect(bo).await;
    let party = stream.party_until(|party| !is_offline(party)).await;
    assert_eq!(second(&party)["state"], "ready");
    // Entering the party in which they are already changes nothing.
    let party = community.join(bo, &code).await.json();
    assert_eq!(second(&party)["state"], "ready");

    let remove = format!("/members/{}", bo.id);
    for (by, path) in [(bo, ""), (ada, &*remove)] {
        community.show(bo, card(json!("ready"))).await;
        let answer = community.party(by, "DELETE", path, Value::Null).await;
        assert!(answer.status.is_success(), "{}", answer.text);
        let refused = community.send_card(bo, card(json!("ready"))).await;
        refused.is_error(409, "no_party");
        let party = community.party_of(ada).await;
        code = party["code"].as_str().unwrap().to_owned();
        let party = community.join(bo, &code).await.json();
        assert_eq!(party["members"][1]["id"], *bo.id);
        assert_eq!(*second(&party), Value::Null);
    }
    // Nor does it come along to another party.
    community.show(bo, card(json!("ready"))).await;
    community.new_party(bo).await;
    let party = community.party_of(bo).await;
    assert_eq!(party["members"][0]["card"], Value::Null);
}

#[tokio::test]
async fn a_card_is_only_taken_as_agreed() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    for nobody_is_told in [card(json!("ready")), Value::Null] {
        let refused = community.send_card(ada, nobody_is_told).await;
        refused.is_error(409, "no_party");
    }
    community.new_party(ada).await;
    let ship = |id: &str, name: &str| {
        let ship = json!({ "id": id, "name": name });
        json!({ "card": { "ship": ship, "state": null } })
    };
    let state = |state: Value| json!({ "card": { "ship": null, "state": state } });
    let (long, wide) = ("x".repeat(65), "é".repeat(81));
    for wrong in [
        json!([]),
        json!({}),
        json!({ "card": 1 }),
        json!({ "card": { "ship": "Gladius", "state": null } }),
        json!({ "card": { "ship": { "id": "gladius" }, "state": null } }),
        ship("", "Gladius"),
        ship("Gladius", "Gladius"),
        ship("../me", "Gladius"),
        ship("gladiüs", "Gladius"),
        ship(&long, "Gladius"),
        ship("gladius", &wide),
        ship("gladius", " \u{200b} "),
        state(json!(1)),
        state(json!("")),
        state(json!("Need help")),
        state(json!(long)),
    ] {
        let what = wrong.to_string();
        let answer = community.api("PUT", CARD, &ada.token, Some(wrong)).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{what}");
        answer.is_error(400, "bad_request");
    }
    assert_eq!(
        community.party_of(ada).await["members"][0]["card"],
        json!(null)
    );
    // Something newer may send more, and know other states.
    let (id, name) = ("x".repeat(64), "é".repeat(80));
    let ship = json!({ "id": id, "name": format!(" \u{202e}{name}\n"), "size": 1 });
    let more = json!({ "ship": ship, "state": "state-of-tomorrow-2", "at": 1 });
    community.show(ada, more).await;
    let party = community.party_of(ada).await;
    let shown = &party["members"][0]["card"];
    assert_eq!(shown["ship"], json!({ "id": id, "name": name }));
    assert_eq!(shown["state"], "state-of-tomorrow-2");
    assert!(shown["at"].as_u64().unwrap() > 1);
}

#[tokio::test]
async fn whoever_changes_their_card_on_and_on_is_told_to_wait() {
    let mut community = Community::new().await;
    community.nothing_comes_back();
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let number = |number: usize| card(json!(format!("state-{number}")));
    for at in 0..20 {
        community.show(ada, number(at)).await;
        // The same again tells nobody anything, so it doesn't count.
        community.show(ada, number(at)).await;
    }
    let limited = community.send_card(ada, number(20)).await;
    limited.is_error(429, "rate_limited");
    let wait: u64 = limited.header("retry-after").parse().unwrap();
    assert!((1..=2).contains(&wait), "{wait}");
    // Others have their own, and nobody has to leave a card there.
    community.show(bo, number(0)).await;
    community.show(ada, Value::Null).await;
    community
        .send_card(ada, number(20))
        .await
        .is_error(429, "rate_limited");
    sleep(Duration::from_secs(wait)).await;
    community.show(ada, number(20)).await;

    // Many players can share one address. What they need for all else isn't used
    // up by cards.
    let from = async |method: &str, path: &str| {
        let bearer = format!("Bearer {}", ada.token);
        let headers = [("x-star-map-api", "1"), ("authorization", &*bearer)];
        let body = (method == "PUT").then(|| json!({ "card": null }));
        let answer = community.send_from("9.9.9.9", method, path, &headers, body);
        answer.await.status
    };
    let mut answered = 0;
    while from("PUT", CARD).await == StatusCode::NO_CONTENT {
        answered += 1;
        assert!(answered < 1000, "there is no limit");
    }
    assert!(answered >= 400, "{answered}");
    assert_eq!(from("GET", "/v1/me").await, StatusCode::OK);
}

const VITALS: &str = "/v1/live/vitals";
/// Without a word for so long nobody is shown it any more.
const STALE: Duration = Duration::from_secs(20);

/// All that there is, as the app sends it.
fn flying(health: u32) -> Value {
    json!({
        "vehicle": {
            "name": "Aegis Hammerhead", "class": "AEGS_Hammerhead", "kind": "ship",
            "health": health, "shields": { "level": 90, "faces": [100, 80, 0, 100] },
            "warnings": ["missile", "hit"], "decoys": 40, "noise": 5,
            "weapons": { "ready": 5, "total": 6 }, "landed": false, "mode": "scm",
            "quantum": { "state": "traveling", "destination": "Daymar", "eta": 42 },
        },
        "player": {
            "health": 100, "oxygen": 98, "hunger": 60, "thirst": 55, "condition": "up",
            "seat": "pilot",
        },
    })
}

/// Of somebody on foot.
fn walking(health: u32) -> Value {
    json!({ "player": { "health": health } })
}

impl Community {
    pub async fn send_vitals(&self, person: &Person, vitals: Value) -> Answer {
        let body = Some(json!({ "vitals": vitals }));
        self.api("PUT", VITALS, &person.token, body).await
    }

    pub async fn tell_vitals(&self, person: &Person, vitals: Value) {
        let answer = self.send_vitals(person, vitals).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
        assert_eq!(answer.text, "");
    }
}

impl Stream {
    /// The next line that says anything.
    async fn next(&mut self) -> Value {
        for _ in 0..10 {
            let line = self.line().await.expect("the stream ended");
            if line["type"] != "ping" {
                return line;
            }
        }
        panic!("nothing was told for minutes");
    }

    /// How the party is doing, if that is the next line.
    async fn only_vitals(&mut self) -> Value {
        let mut line = self.next().await;
        assert_eq!(line["type"], "vitals", "{line}");
        line["members"].take()
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn a_party_is_told_how_its_members_are_doing() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo, cy]);
    let (_connected, code) = community.all_in_a_party(&[ada, bo]).await;
    let mut stream = community.watch(ada).await;
    assert_eq!(stream.state().await["party"]["vitals"], true);
    settled(&mut stream).await;

    // Told as it was sent, at once and without a new state.
    let started = Clock::now();
    community.tell_vitals(bo, flying(87)).await;
    let members = stream.only_vitals().await;
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    assert_eq!(members, json!({ &*bo.id: flying(87) }));
    // What the game doesn't say is left out. Only who has changed is in it.
    let unknown = json!({
        "vehicle": {
            "name": "Greycat PTV", "class": "", "kind": "ground", "health": null,
            "shields": { "level": 0, "faces": null }, "warnings": [], "decoys": null,
            "noise": null, "weapons": null, "landed": null, "mode": null,
            "quantum": { "state": "off", "destination": null, "eta": null },
        },
        "player": null,
    });
    community.tell_vitals(ada, unknown).await;
    let known = json!({ "vehicle": {
        "name": "Greycat PTV", "class": "", "kind": "ground", "shields": { "level": 0 },
        "warnings": [], "quantum": { "state": "off" },
    } });
    assert_eq!(stream.only_vitals().await, json!({ &*ada.id: known }));
    // The same again is nothing new.
    community.tell_vitals(bo, flying(87)).await;
    let mut other_order = flying(87);
    other_order["vehicle"]["warnings"] = json!(["hit", "missile", "hit"]);
    community.tell_vitals(bo, other_order).await;
    stream.is_quiet(SECOND * 3).await;

    // Who comes later is told everything, after who is in the party.
    let mut late = community.watch(cy).await;
    settled(&mut late).await;
    community.join(cy, &code).await;
    assert_eq!(late.next().await["party"]["members"][2]["id"], *cy.id);
    let everything = json!({ &*ada.id: known, &*bo.id: flying(87) });
    assert_eq!(late.only_vitals().await, everything);
    // And so is another computer.
    let mut second = community.watch(ada).await;
    assert_eq!(second.next().await["type"], "state");
    assert_eq!(second.only_vitals().await, everything);

    // Whoever comes and shares it at once is named first.
    let has = |count| move |party: &Value| party["members"].as_array().unwrap().len() == count;
    stream.party_until(has(3)).await;
    community.party(cy, "DELETE", "", Value::Null).await;
    stream.party_until(has(2)).await;
    sleep(SECOND * 2).await;
    community.join(cy, &code).await;
    community.tell_vitals(cy, walking(50)).await;
    assert_eq!(stream.next().await["party"]["members"][2]["id"], *cy.id);
    let members = stream.only_vitals().await;
    assert_eq!(members, json!({ &*cy.id: walking(50) }));
    sleep(SECOND * 2).await;
    let started = Clock::now();
    community.tell_vitals(bo, Value::Null).await;
    assert_eq!(stream.only_vitals().await, json!({ &*bo.id: null }));
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    community.tell_vitals(bo, Value::Null).await;
    stream.is_quiet(SECOND * 3).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn how_a_party_is_doing_is_told_once_a_second_and_holds_up_nothing() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo, cy]);
    let (_connected, _) = community.all_in_a_party(&[ada, bo, cy]).await;
    let mut stream = community.watch(ada).await;
    settled(&mut stream).await;
    community.tell_vitals(bo, walking(100)).await;
    stream.only_vitals().await;
    let first = Clock::now();
    // All that comes meanwhile is one line, with the latest of each.
    for health in [90, 80] {
        sleep(SECOND / 4).await;
        community.tell_vitals(bo, walking(health)).await;
        community.tell_vitals(cy, walking(health + 1)).await;
    }
    let both = json!({ &*bo.id: walking(80), &*cy.id: walking(81) });
    assert_eq!(stream.only_vitals().await, both);
    let waited = first.elapsed();
    assert!((SECOND..SECOND + SOON).contains(&waited), "{waited:?}");
    // Not even that there is nothing more to be seen comes sooner.
    let last = Clock::now();
    community.tell_vitals(bo, Value::Null).await;
    assert_eq!(stream.only_vitals().await, json!({ &*bo.id: null }));
    let waited = last.elapsed();
    assert!((SECOND..SECOND + SOON).contains(&waited), "{waited:?}");
    // Who is seen again as before was never away.
    community.tell_vitals(cy, Value::Null).await;
    community.tell_vitals(cy, walking(81)).await;
    stream.is_quiet(SECOND * 3).await;

    // Neither waits for the other: not what is told soon, and not what is told
    // later together with more of it.
    let sending = async {
        for health in 10..16 {
            community.tell_vitals(bo, walking(health)).await;
            sleep(SECOND).await;
        }
    };
    let changing = async {
        sleep(SECOND / 2).await;
        let carded = Clock::now();
        community.show(cy, card(json!("ready"))).await;
        sleep(SECOND).await;
        let placed = Clock::now();
        let place = json!({ "ship": null, "place": ["Lorville"] });
        community.share(cy, place).await;
        (carded, placed)
    };
    let reading = async {
        let (mut told, mut vitals) = (Vec::new(), Vec::new());
        while told.len() < 2 || vitals.len() < 6 {
            let is_state = stream.next().await["type"] == "state";
            let times = if is_state { &mut told } else { &mut vitals };
            times.push(Clock::now());
        }
        (told, vitals)
    };
    let ((), (carded, placed), (told, vitals)) = tokio::join!(sending, changing, reading);
    let (soon, later) = (told[0] - carded, told[1] - placed);
    assert!(soon < SOON, "{soon:?}");
    assert!(
        (SECOND * 2..SECOND * 2 + SOON).contains(&later),
        "{later:?}"
    );
    for pair in vitals.windows(2) {
        let between = pair[1] - pair[0];
        assert!((SECOND..SECOND + SOON).contains(&between), "{between:?}");
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn nobody_outside_the_party_notices_how_it_is_doing() {
    let community = Community::new().await;
    let people = community.people(4).await;
    let [ada, bo, cy, di] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di]);
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let mut outside = Vec::new();
    for person in [cy, di] {
        outside.push(community.watch(person).await);
    }
    community.new_party(cy).await;
    for stream in &mut outside {
        settled(stream).await;
    }
    let told = community.app.store().live().changes();
    for health in [90, 80, 70] {
        community.tell_vitals(bo, flying(health)).await;
        community.tell_vitals(ada, flying(health)).await;
        sleep(SECOND).await;
    }
    community.tell_vitals(bo, Value::Null).await;
    assert!(!told.has_changed().unwrap(), "every stream was woken");
    for stream in &mut outside {
        stream.is_quiet(SECOND * 2).await;
    }
    // Nor who has left, or comes to another party.
    let mut own = community.watch(bo).await;
    own.vitals().await;
    community.party(bo, "DELETE", "", Value::Null).await;
    assert_eq!(own.next().await["party"], Value::Null);
    community.tell_vitals(ada, flying(60)).await;
    own.is_quiet(SECOND * 2).await;
    community.new_party(bo).await;
    assert_eq!(own.next().await["party"]["leader"], *bo.id);
    // They had seen Ada, so they are told that they don't any more.
    assert_eq!(own.only_vitals().await, json!({ &*ada.id: null }));
    community.tell_vitals(ada, flying(50)).await;
    own.is_quiet(SECOND * 2).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn how_somebody_is_doing_ends_with_their_part_in_the_party() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo, cy]);
    let mut stream = community.watch(ada).await;
    let mut code = community.new_party(ada).await;
    let is = |person: &Person, vitals: Value| json!({ &*person.id: vitals });

    // With the connection it came over, although a short break doesn't show.
    let connected = community.connect(bo).await;
    community.join(bo, &code).await;
    let started = Clock::now();
    community.tell_vitals(bo, walking(50)).await;
    assert_eq!(stream.vitals().await, is(bo, walking(50)));
    drop(connected);
    assert_eq!(stream.vitals().await, is(bo, Value::Null));
    let waited = started.elapsed();
    assert!((STALE..STALE + SOON).contains(&waited), "{waited:?}");
    let refused = community.send_vitals(bo, walking(40)).await;
    refused.is_error(400, "bad_request");
    community.tell_vitals(bo, Value::Null).await;

    let _bo = community.connect(bo).await;
    let _cy = community.connect(cy).await;
    let remove = format!("/v1/party/members/{}", bo.id);
    let account = format!("/v1/accounts/{}", cy.id);
    for (person, method, path, by) in [
        (bo, "DELETE", "/v1/party", bo),
        (bo, "DELETE", &*remove, ada),
        (bo, "DELETE", "/v1/session", bo),
        (cy, "DELETE", &*account, ada),
    ] {
        assert_eq!(community.join(person, &code).await.status, StatusCode::OK);
        community.tell_vitals(person, walking(50)).await;
        assert_eq!(stream.vitals().await, is(person, walking(50)), "{path}");
        sleep(SECOND).await;
        let started = Clock::now();
        let answer = community.api(method, path, &by.token, None).await;
        assert!(answer.status.is_success(), "{path}: {}", answer.text);
        assert_eq!(stream.vitals().await, is(person, Value::Null), "{path}");
        assert!(started.elapsed() < SOON, "{path}");
        let party = community.watch(ada).await.state().await["party"].clone();
        code = party["code"].as_str().unwrap().to_owned();
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn another_party_is_told_everything_anew() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let mut stream = community.watch(ada).await;
    let is = |vitals: Value| json!({ &*bo.id: vitals });
    community.tell_vitals(bo, walking(50)).await;
    assert_eq!(stream.vitals().await, is(walking(50)));
    // Both are in another before the reader could be told that Bo had left. It is
    // the same as before, but the reader may have forgotten it with the party.
    let code = community.new_party(bo).await;
    community.tell_vitals(bo, walking(50)).await;
    community.join(ada, &code).await;
    assert_eq!(stream.next().await["party"]["code"], *code);
    assert_eq!(stream.only_vitals().await, is(walking(50)));
    // What was meant for one party doesn't come along to the next.
    let code = community.new_party(bo).await;
    community.join(ada, &code).await;
    assert_eq!(stream.vitals().await, is(Value::Null));
    stream.is_quiet(SECOND * 3).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn only_the_computer_that_shares_how_somebody_is_doing_ends_it() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    tokio::time::resume();
    let (token, id) = community.sign_in(user(1), None).await;
    tokio::time::pause();
    let laptop = Person { token, id };
    let _here = community.say_here(&[ada, bo, &laptop]);
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let connected = community.connect(&laptop).await;
    let mut stream = community.watch(ada).await;
    community.tell_vitals(bo, walking(50)).await;
    community.tell_vitals(&laptop, Value::Null).await;
    assert_eq!(stream.vitals().await, json!({ &*bo.id: walking(50) }));
    // The latest one counts, and nothing is left of the other.
    community.tell_vitals(&laptop, walking(60)).await;
    assert_eq!(stream.vitals().await, json!({ &*bo.id: walking(60) }));
    community.tell_vitals(bo, Value::Null).await;
    stream.is_quiet(SECOND * 3).await;
    let started = Clock::now();
    drop(connected);
    assert_eq!(stream.vitals().await, json!({ &*bo.id: null }));
    assert!(started.elapsed() < STALE, "{:?}", started.elapsed());
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn what_stops_coming_does_not_go_on_looking_live() {
    let mut community = Community::new().await;
    community.nothing_comes_back();
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo, cy]);
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let (mut stream, mut outside) = (community.watch(ada).await, community.watch(cy).await);
    settled(&mut stream).await;
    settled(&mut outside).await;
    community.show(bo, card(json!("ready"))).await;
    assert_eq!(second(&stream.next().await["party"])["state"], "ready");
    // Nothing else happens that would make the server look.
    community.tell_vitals(bo, walking(50)).await;
    let started = Clock::now();
    assert_eq!(stream.only_vitals().await, json!({ &*bo.id: walking(50) }));
    assert_eq!(stream.only_vitals().await, json!({ &*bo.id: null }));
    let waited = started.elapsed();
    assert!((STALE..STALE + SOON).contains(&waited), "{waited:?}");

    // The same again tells nobody anything, but that it is still so.
    community.tell_vitals(bo, walking(50)).await;
    assert_eq!(stream.only_vitals().await, json!({ &*bo.id: walking(50) }));
    for _ in 0..20 {
        let while_lost = Duration::from_secs(13);
        tokio::join!(stream.is_quiet(while_lost), outside.is_quiet(while_lost));
        community.tell_vitals(bo, walking(50)).await;
    }
    let last = Clock::now();
    assert_eq!(stream.only_vitals().await, json!({ &*bo.id: null }));
    let waited = last.elapsed();
    assert!((STALE..STALE + SOON).contains(&waited), "{waited:?}");
    // The card is what somebody chose, so it stays.
    assert_eq!(second(&community.party_of(ada).await)["state"], "ready");
    outside.is_quiet(SECOND).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn how_somebody_is_doing_is_only_taken_as_agreed() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let refused = community.send_vitals(ada, walking(50)).await;
    refused.is_error(400, "bad_request");
    assert!(refused.text.contains("live connection"), "{}", refused.text);
    let mut stream = community.watch(ada).await;
    let refused = community.send_vitals(ada, walking(50)).await;
    refused.is_error(409, "no_party");
    community.tell_vitals(ada, Value::Null).await;
    community.new_party(ada).await;

    let with = |path: &str, value: Value| {
        let mut vitals = flying(87);
        *vitals.pointer_mut(path).expect(path) = value;
        json!({ "vitals": vitals })
    };
    let wide = "é".repeat(81);
    for wrong in [
        json!([]),
        json!({}),
        json!({ "vitals": 1 }),
        json!({ "vitals": { "vehicle": { "name": "Gladius" } } }),
        with("/vehicle/name", json!(" \u{200b}")),
        with("/vehicle/name", json!(wide)),
        with("/vehicle/class", json!(wide)),
        with("/vehicle/class", Value::Null),
        with("/vehicle/kind", json!("train")),
        with("/vehicle/health", json!(101)),
        with("/vehicle/health", json!(-1)),
        with("/vehicle/health", json!(50.5)),
        with("/vehicle/health", json!("50")),
        with("/vehicle/shields/level", json!(101)),
        with("/vehicle/shields/faces", json!([])),
        with("/vehicle/shields/faces", json!([1, 2, 3])),
        with("/vehicle/shields/faces", json!([1, 2, 3, 4, 5])),
        with("/vehicle/shields/faces", json!([1, null])),
        with("/vehicle/shields/faces", json!([1, 101])),
        with("/vehicle/warnings", json!(["bored"])),
        with("/vehicle/decoys", json!(10_000)),
        with("/vehicle/noise", json!(10_000)),
        with("/vehicle/weapons", json!({ "ready": 1 })),
        with("/vehicle/weapons/total", json!(10_000)),
        with("/vehicle/landed", json!(1)),
        with("/vehicle/mode", json!("fast")),
        with("/vehicle/quantum/state", json!("lost")),
        with("/vehicle/quantum/destination", json!(wide)),
        with("/vehicle/quantum/eta", json!(86_401)),
        with("/player/oxygen", json!(101)),
        with("/player/condition", json!("asleep")),
        with("/player/seat", json!("window")),
    ] {
        let what = wrong.to_string();
        let answer = community.api("PUT", VITALS, &ada.token, Some(wrong)).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{what}");
    }
    // Names are cleaned, and what isn't known here goes no further.
    let mut more = with("/vehicle/name", json!(" \u{202e}Aegis\nHammerhead "));
    more["vitals"]["vehicle"]["cargo"] = json!(["Gold"]);
    more["vitals"]["position"] = json!([1, 2, 3]);
    let answer = community.api("PUT", VITALS, &ada.token, Some(more)).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    assert_eq!(stream.vitals().await, json!({ &*ada.id: flying(87) }));
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn once_a_second_is_enough_for_a_player_and_not_too_much_for_an_address() {
    let mut community = Community::new().await;
    community.nothing_comes_back();
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    for health in 50..60 {
        community.tell_vitals(ada, walking(health)).await;
    }
    let limited = community.send_vitals(ada, walking(60)).await;
    limited.is_error(429, "rate_limited");
    assert_eq!(limited.header("retry-after"), "1");
    community.tell_vitals(bo, walking(60)).await;
    community.tell_vitals(ada, Value::Null).await;
    for health in 0..30 {
        sleep(SECOND).await;
        community.tell_vitals(ada, walking(health)).await;
    }
    // It has nothing to do with any other allowance.
    community.show(ada, card(json!("ready"))).await;
    community
        .share(ada, json!({ "ship": null, "place": [] }))
        .await;

    let from = async |method: &str, path: &str| {
        let bearer = format!("Bearer {}", ada.token);
        let headers = [("x-star-map-api", "1"), ("authorization", &*bearer)];
        let body = (method == "PUT").then(|| json!({ "vitals": null, "status": null }));
        let answer = community.send_from("9.9.9.9", method, path, &headers, body);
        answer.await.status
    };
    let mut answered = 0;
    while from("PUT", VITALS).await == StatusCode::NO_CONTENT {
        answered += 1;
        assert!(answered < 2000, "there is no limit");
    }
    assert!(answered >= 900, "{answered}");
    assert_eq!(from("GET", "/v1/me").await, StatusCode::OK);
    let status = from("PUT", "/v1/live/status").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn a_party_that_is_much_to_tell_is_told_less_often() {
    const MANY: usize = 35;
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let mut stream = community.watch(ada).await;
    let code = community.new_party(ada).await;
    let mut others = Vec::new();
    for (number, token) in community.many(MANY).into_iter().enumerate() {
        let id = format!("extra{number}");
        let person = Person { token, id };
        let connected = community.connect(&person).await;
        assert_eq!(community.join(&person, &code).await.status, StatusCode::OK);
        others.push((person, connected));
    }
    settled(&mut stream).await;
    let wide = "\u{1f680}".repeat(80);
    let mut vitals = flying(0);
    for path in ["name", "class", "quantum"] {
        vitals["vehicle"][path] = json!(wide);
    }
    vitals["vehicle"]["quantum"] = json!({ "state": "aligning", "destination": wide });
    let tell = async |health: u32| {
        for (person, _) in &others {
            let mut vitals = vitals.clone();
            vitals["vehicle"]["health"] = json!(health);
            community.tell_vitals(person, vitals).await;
        }
    };
    let (sender, mut lines) = tokio::sync::mpsc::unbounded_channel();
    let reading = tokio::spawn(async move {
        loop {
            let _ = sender.send((stream.vitals().await, Clock::now()));
        }
    });
    let mut all_at_once = async || {
        loop {
            let (members, at) = lines.recv().await.unwrap();
            let members = members.as_object().unwrap().clone();
            if members.len() == MANY || members.values().any(Value::is_null) {
                return (members, at);
            }
        }
    };
    for health in 0..30 {
        tell(health).await;
        sleep(SECOND).await;
    }
    let ((_, first), (_, second)) = (all_at_once().await, all_at_once().await);
    let waited = second - first;
    assert!((SECOND * 4..SECOND * 10).contains(&waited), "{waited:?}");
    // That somebody wants to be seen no longer doesn't wait so long.
    sleep(SECOND * 12).await;
    let quiet_until = Clock::now();
    tell(50).await;
    while all_at_once().await.1 < quiet_until {}
    let started = Clock::now();
    let gone = &others[0].0;
    community.tell_vitals(gone, Value::Null).await;
    let (members, at) = all_at_once().await;
    assert_eq!(members[&gone.id], Value::Null);
    assert!(at - started < SECOND + SOON, "{:?}", at - started);
    reading.abort();
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn a_browser_is_not_told_how_the_party_is_doing() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let now = community.app.now();
    let player = crate::discord::Player {
        id: "90000".into(),
        name: "player0".into(),
    };
    let signing_in = move |database: &mut Database| {
        let (secret, _) = database.sign_in_on_web(&player, None, None, now)?;
        Ok(secret)
    };
    let secret = community.app.store().run(signing_in).await.unwrap();
    let cookie = format!("{WEB_COOKIE}={secret}");
    let answer = community.stream_with(("cookie", &cookie)).await;
    let mut tab = Stream {
        body: answer.into_body(),
    };
    let mut stream = community.watch(ada).await;
    community.new_party(ada).await;
    settled(&mut tab).await;
    community.tell_vitals(ada, walking(50)).await;
    stream.vitals().await;
    tab.is_quiet(SECOND * 3).await;
}
