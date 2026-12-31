//! What the board of a party shows: the cards that its members choose.

use tokio::time::{Instant as Clock, sleep};

use super::{
    live::{GRACE, Person, SECOND},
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
