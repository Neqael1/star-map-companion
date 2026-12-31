//! What the members of a party share with each other, and that nobody else
//! notices anything of it.

use tokio::time::{Instant as Clock, sleep};

use super::{
    live::{Connected, GRACE, Person, SECOND, Stream, agreed, sorted},
    *,
};
use crate::live::SHARED_TELEMETRY;

/// The delay within which changes are told together, and some more.
pub const SOON: Duration = Duration::from_millis(500);

fn in_a_ship(place: &[&str]) -> Value {
    json!({
        "ship": { "name": "Drake Caterpillar", "class": "DRAK_Caterpillar" }, "place": place,
    })
}

impl Community {
    async fn send_status(&self, person: &Person, status: Value) -> Answer {
        let body = Some(json!({ "status": status }));
        self.api("PUT", "/v1/live/status", &person.token, body)
            .await
    }

    /// Share this, as far as that is allowed.
    pub async fn share(&self, person: &Person, status: Value) {
        let is_refused = !SHARED_TELEMETRY && !status.is_null();
        let answer = self.send_status(person, status).await;
        if is_refused {
            answer.is_error(403, "sharing_off");
            return;
        }
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
        assert_eq!(answer.text, "");
    }

    /// Make a squad and return its ID.
    pub async fn new_squad(&self, by: &Person, name: &str) -> String {
        let body = json!({ "name": name });
        let answer = self.party(by, "POST", "/squads", body).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        let party = answer.json();
        let squad = party["squads"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(
            (&squad["name"], &squad["lead"]),
            (&json!(name), &json!(null))
        );
        squad["id"].as_str().unwrap().to_owned()
    }

    async fn put_in_squad(&self, by: &Person, who: &Person, squad: Value) -> Answer {
        let path = format!("/members/{}/squad", who.id);
        self.party(by, "PUT", &path, json!({ "squad": squad }))
            .await
    }

    /// Everybody's app is connected and in one party, which the first leads.
    pub async fn all_in_a_party(&self, people: &[&Person]) -> (Vec<Connected>, String) {
        let mut connected = Vec::new();
        for person in people {
            connected.push(self.connect(person).await);
        }
        let code = self.new_party(people[0]).await;
        for person in &people[1..] {
            assert_eq!(self.join(person, &code).await.status, StatusCode::OK);
        }
        (connected, code)
    }
}

impl Stream {
    /// Read on until the party is as it should be.
    pub async fn party_until(&mut self, is_so: impl Fn(&Value) -> bool) -> Value {
        loop {
            let state = self.state().await;
            if is_so(&state["party"]) {
                return state["party"].clone();
            }
        }
    }
}

fn has(count: usize) -> impl Fn(&Value) -> bool {
    move |party| {
        let members = party["members"].as_array();
        members.is_some_and(|members| members.len() == count)
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn a_party_sees_ships_places_and_squads_as_agreed() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let mut stream = community.watch(ada).await;
    let _bo = community.connect(bo).await;
    let code = community.new_party(ada).await;
    let status = in_a_ship(&["Stanton", "Hurston", "Lorville"]);
    community.share(ada, status.clone()).await;
    let red = community.new_squad(ada, "Red").await;
    let blue = community.new_squad(ada, "Blue").await;

    // Who joins gets everything with the answer.
    let member = |person: &Person, name: &str, squad: Value, status: Value| {
        json!({
            "id": person.id, "name": name, "online": true, "squad": squad, "status": status,
        })
    };
    let party = |squads: Value, members: [Value; 2]| {
        agreed(
            json!({ "code": code, "leader": ada.id, "hauls": [], "squads": squads, "cards": true, "members": members }),
        )
    };
    let expected = party(
        json!([
            { "id": red, "name": "Red", "lead": null },
            { "id": blue, "name": "Blue", "lead": null },
        ]),
        [
            member(ada, "player0", json!(null), status.clone()),
            member(bo, "player1", json!(null), json!(null)),
        ],
    );
    assert_eq!(community.join(bo, &code).await.json(), expected);
    stream.party_until(|party| *party == expected).await;

    // Everything that happens now comes together in one line.
    let on_foot = json!({ "ship": null, "place": [] });
    community.share(bo, on_foot.clone()).await;
    let answer = community.put_in_squad(bo, bo, json!(blue)).await;
    assert_eq!(answer.json()["members"][1]["squad"], *blue);
    let path = format!("/squads/{blue}");
    let change = json!({ "name": "Navy", "lead": bo.id });
    let answer = community.party(ada, "PUT", &path, change).await.json();
    let expected = party(
        json!([
            { "id": red, "name": "Red", "lead": null },
            { "id": blue, "name": "Navy", "lead": bo.id },
        ]),
        [
            member(ada, "player0", json!(null), status.clone()),
            member(bo, "player1", json!(blue), on_foot.clone()),
        ],
    );
    assert_eq!(answer, expected);
    assert_eq!(stream.state().await["party"], expected);

    // What is left out stays, and only null takes the lead away.
    let answer = community.party(ada, "PUT", &path, json!({})).await.json();
    assert_eq!(answer, expected);
    let answer = community.party(ada, "PUT", &path, json!({ "lead": null }));
    let party = answer.await.json();
    assert_eq!(
        party["squads"][1],
        json!({ "id": blue, "name": "Navy", "lead": null })
    );
    let answer = community.party(ada, "DELETE", &path, Value::Null).await;
    let party = answer.json();
    assert_eq!(
        party["squads"],
        json!([{ "id": red, "name": "Red", "lead": null }])
    );
    assert_eq!(
        party["members"][1],
        member(bo, "player1", json!(null), on_foot)
    );
    community.share(ada, Value::Null).await;
    let gone = |party: &Value| party["members"][0]["status"].is_null();
    stream.party_until(gone).await;
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn nobody_outside_the_party_notices_what_is_shared_in_it() {
    let community = Community::new().await;
    let people = community.people(5).await;
    let [ada, bo, cy, di, ed] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di, ed]);
    // Bo is in the party and appears offline, and Di does so outside of it.
    community.appear(bo, false).await;
    community.appear(di, false).await;
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let mut outside = Vec::new();
    for person in [cy, di] {
        outside.push(community.watch(person).await);
    }
    community.new_party(cy).await;
    for stream in &mut outside {
        while tokio::time::timeout(SECOND, stream.state()).await.is_ok() {}
    }
    // All that somebody else can ask for, as far as it doesn't tell the time.
    let read = async || {
        let mut all = Vec::new();
        for path in ["accounts", "ranks", "status"] {
            let path = format!("/v1/{path}");
            all.push(community.api("GET", &path, &cy.token, None).await.text);
        }
        all
    };
    let before = read().await;

    let told = community.app.store().live().changes();
    for place in ["Lorville", "Area18", "Orison"] {
        for person in [ada, bo] {
            community.share(person, in_a_ship(&[place])).await;
        }
        sleep(SECOND).await;
    }
    community.share(ada, Value::Null).await;
    assert!(!told.has_changed().unwrap(), "every stream was woken");
    let red = community.new_squad(ada, "Red").await;
    community.put_in_squad(bo, bo, json!(red)).await;
    let lead = json!({ "lead": bo.id });
    community
        .party(ada, "PUT", &format!("/squads/{red}"), lead)
        .await;
    for stream in &mut outside {
        stream.is_quiet(SECOND * 2).await;
    }
    assert_eq!(read().await, before);
    // The own party of an outsider has nothing of it either.
    let own = community.new_party(cy).await;
    let party = community.join(di, &own).await;
    assert!(!party.text.contains("Orison") && !party.text.contains("Red"));
    for stream in &mut outside {
        while tokio::time::timeout(SECOND, stream.state()).await.is_ok() {}
    }

    // Nor does it change when something else is told.
    let mut waited = Vec::new();
    for shares in [false, true] {
        if shares {
            community.share(bo, in_a_ship(&["Levski"])).await;
            sleep(Duration::from_millis(100)).await;
            community.share(ada, in_a_ship(&["Levski"])).await;
        }
        let started = Clock::now();
        let coming = community.connect(ed).await;
        assert_eq!(outside[0].online().await, sorted(&[ada, cy, ed]));
        waited.push(started.elapsed());
        drop(coming);
        assert_eq!(outside[0].online().await, sorted(&[ada, cy]));
        outside[0].is_quiet(SECOND).await;
    }
    let differs = waited[0].abs_diff(waited[1]);
    assert!(differs < Duration::from_millis(20), "{waited:?}");
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn what_somebody_shares_ends_with_their_part_in_the_party() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let mut watcher = community.watch(ada).await;
    let mut code = community.new_party(ada).await;
    let red = community.new_squad(ada, "Red").await;
    let _bo = community.connect(bo).await;
    let _cy = community.connect(cy).await;
    let remove = |person: &Person| format!("/v1/party/members/{}", person.id);
    let account = |person: &Person| format!("/v1/accounts/{}", person.id);
    for (person, method, path, by) in [
        (bo, "DELETE", "/v1/party".to_owned(), bo),
        (bo, "DELETE", remove(bo), ada),
        (bo, "DELETE", "/v1/session".to_owned(), bo),
        (cy, "DELETE", account(cy), ada),
    ] {
        community.join(person, &code).await;
        community.share(person, in_a_ship(&["Lorville"])).await;
        community.put_in_squad(person, person, json!(red)).await;
        let lead = json!({ "lead": person.id });
        let squad = format!("/squads/{red}");
        community.party(ada, "PUT", &squad, lead).await;
        let leads = |party: &Value| party["squads"][0]["lead"] == *person.id;
        let party = watcher.party_until(leads).await;
        assert_eq!(party["members"][1]["status"]["place"][0], "Lorville");

        let started = Clock::now();
        let answer = community.api(method, &path, &by.token, None).await;
        assert!(answer.status.is_success(), "{path}: {}", answer.text);
        // The one who is gone is told nothing more.
        assert!(by.id == ada.id || answer.text.is_empty());
        let party = watcher.party_until(has(1)).await;
        assert!(started.elapsed() < SOON, "{path}");
        assert_eq!(party["squads"][0]["lead"], Value::Null, "{path}");
        code = party["code"].as_str().unwrap().to_owned();
    }
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn a_second_computer_neither_ends_nor_keeps_what_the_first_shares() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    tokio::time::resume();
    let (token, id) = community.sign_in(user(1), None).await;
    tokio::time::pause();
    let laptop = Person { token, id };
    let _here = community.say_here(&[ada, bo, &laptop]);
    let mut watcher = community.watch(ada).await;
    let (first, second) = (
        community.connect(bo).await,
        community.connect(&laptop).await,
    );
    let code = community.new_party(ada).await;
    community.join(bo, &code).await;
    community.share(bo, in_a_ship(&["Lorville"])).await;
    community.share(&laptop, Value::Null).await;
    let is_at = |place: Value| move |party: &Value| party["members"][1]["status"]["place"] == place;
    watcher.party_until(is_at(json!(["Lorville"]))).await;
    drop(first);
    let started = Clock::now();
    let party = watcher.party_until(is_at(Value::Null)).await;
    let waited = started.elapsed();
    assert!((GRACE..GRACE + SECOND).contains(&waited), "{waited:?}");
    assert_eq!(party["members"][1]["online"], true);

    // The laptop shares now, until its session ends, and nobody waits for that.
    let _first = community.connect(bo).await;
    community.share(bo, in_a_ship(&["Lorville"])).await;
    community.share(&laptop, in_a_ship(&["Area18"])).await;
    watcher.party_until(is_at(json!(["Area18"]))).await;
    community
        .api("DELETE", "/v1/session", &laptop.token, None)
        .await;
    let started = Clock::now();
    let party = watcher.party_until(is_at(Value::Null)).await;
    assert!(started.elapsed() < SOON);
    assert_eq!(party["members"][1]["online"], true);
    drop(second);
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn a_status_is_only_taken_from_the_app_of_a_member_of_a_party() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let status = in_a_ship(&["Lorville"]);
    // Without a party there is nobody to tell, and nothing to end.
    community.share(ada, Value::Null).await;
    let refused = community.send_status(ada, status.clone()).await;
    refused.is_error(400, "bad_request");
    // Nor without a stream, with which it could end.
    community.new_party(ada).await;
    community.share(ada, Value::Null).await;
    let refused = community.send_status(ada, status.clone()).await;
    refused.is_error(400, "bad_request");
    assert!(refused.text.contains("live connection"), "{}", refused.text);
    let _stream = community.connect(ada).await;
    community.share(ada, status.clone()).await;

    let long = "x".repeat(81);
    for wrong in [
        json!([]),
        json!({}),
        json!({ "status": 1 }),
        json!({ "status": {} }),
        json!({ "status": { "ship": null, "place": "Lorville" } }),
        json!({ "status": { "ship": "Caterpillar", "place": [] } }),
        json!({ "status": { "ship": null, "place": [long] } }),
        json!({ "status": { "ship": null, "place": vec!["x"; 9] } }),
    ] {
        let answer = community.api("PUT", "/v1/live/status", &ada.token, Some(wrong));
        answer.await.is_error(400, "bad_request");
    }
    // Something newer may send more.
    let mut more = status.clone();
    more["speed"] = json!(1);
    more["ship"]["crew"] = json!([1]);
    let body = json!({ "status": more, "at": 1 });
    let answer = community.api("PUT", "/v1/live/status", &ada.token, Some(body));
    assert_eq!(answer.await.status, StatusCode::NO_CONTENT);
    let red = community.new_squad(ada, "Red").await;
    let party = community.put_in_squad(ada, ada, json!(red)).await.json();
    assert_eq!(party["members"][0]["status"], status);
}

#[tokio::test]
#[cfg_attr(feature = "shared-telemetry", ignore = "sharing is on")]
async fn while_sharing_is_off_nothing_is_taken_or_shown() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let mut stream = community.watch(ada).await;
    settled(&mut stream).await;
    let refused = community.send_status(bo, in_a_ship(&["Lorville"])).await;
    refused.is_error(403, "sharing_off");
    // An app that doesn't know this must not ask on and on.
    assert_eq!(refused.header("retry-after"), "3600");
    // To take back what may have been shared before is always possible.
    community.share(bo, Value::Null).await;
    // The same goes for how the player is doing.
    let vitals = json!({ "vehicle": null, "player": { "health": 100 } });
    let refused = community.send_vitals(bo, vitals).await;
    refused.is_error(403, "sharing_off");
    assert_eq!(refused.header("retry-after"), "3600");
    community.tell_vitals(bo, Value::Null).await;
    stream.is_quiet(SECOND * 5).await;
    // Squads are chosen by the players, so they stay.
    let red = community.new_squad(ada, "Red").await;
    let party = community.put_in_squad(bo, bo, json!(red)).await.json();
    for member in party["members"].as_array().unwrap() {
        assert_eq!(member["status"], Value::Null);
    }
    assert_eq!(party["members"][1]["squad"], json!(red));
    // Whoever may not share anyway is told why.
    for token in ["", STATE] {
        let body = Some(json!({ "status": in_a_ship(&[]) }));
        let answer = community.api("PUT", "/v1/live/status", token, body).await;
        answer.is_error(401, "signed_out");
    }
}

#[tokio::test]
async fn squads_are_changed_only_by_whom_the_party_lets() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let red = community.new_squad(ada, "Red").await;
    let squad = format!("/squads/{red}");
    let of_ada = format!("/members/{}/squad", ada.id);
    for (person, status, code) in [(bo, 403, "not_allowed"), (cy, 400, "bad_request")] {
        for (method, path, body) in [
            ("POST", "/squads", json!({ "name": "Blue" })),
            ("PUT", &*squad, json!({ "name": "Blue" })),
            ("DELETE", &*squad, Value::Null),
            ("PUT", &*of_ada, json!({ "squad": red })),
        ] {
            let answer = community.party(person, method, path, body).await;
            answer.is_error(status, code);
        }
    }
    for (method, path, body) in [
        ("POST", "/squads", json!({})),
        ("POST", "/squads", json!({ "name": "red" })),
        ("POST", "/squads", json!({ "name": "x".repeat(25) })),
        ("PUT", &*squad, json!({ "lead": bo.id })),
        ("PUT", &*squad, json!({ "lead": 1 })),
        // Left out by mistake, it must not take anybody out of their squad.
        ("PUT", &*of_ada, json!({})),
    ] {
        let answer = community.party(ada, method, path, body).await;
        answer.is_error(400, "bad_request");
    }
    for (method, path) in [
        ("PUT", "/squads/x"),
        ("DELETE", "/squads/x"),
        ("PUT", "/members/x/squad"),
    ] {
        let body = json!({ "squad": null });
        let answer = community.party(ada, method, path, body).await;
        answer.is_error(404, "not_found");
    }
    let answer = community.put_in_squad(bo, bo, json!("x")).await;
    answer.is_error(404, "not_found");
}

#[tokio::test]
async fn what_is_shared_is_never_written_down() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let database = rusqlite::Connection::open(community.folder.0.join("community.db")).unwrap();
    // Counts what others have written since this was opened.
    let written = || {
        let version = database.query_row("PRAGMA data_version", [], |row| row.get::<_, u64>(0));
        version.unwrap()
    };
    let before = written();
    community.share(ada, in_a_ship(&["Lorville"])).await;
    community.new_squad(ada, "Red").await;
    community.share(bo, in_a_ship(&["Lorville"])).await;
    community.share(bo, Value::Null).await;
    community
        .show(ada, json!({ "ship": null, "state": "ready" }))
        .await;
    let vitals = json!({ "player": { "health": 100 } });
    let answer = community.send_vitals(ada, vitals).await;
    assert_eq!(
        answer.status == StatusCode::NO_CONTENT,
        SHARED_TELEMETRY,
        "{}",
        answer.text
    );
    assert_eq!(written(), before);
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn sharing_too_often_is_refused_and_uses_up_nothing_else() {
    let mut community = Community::new().await;
    community.nothing_comes_back();
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    // Also with the same again and again.
    for _ in 0..10 {
        community.share(ada, in_a_ship(&["Lorville"])).await;
    }
    let limited = community.send_status(ada, in_a_ship(&["Area18"])).await;
    limited.is_error(429, "rate_limited");
    let wait: u64 = limited.header("retry-after").parse().unwrap();
    assert!((1..=3).contains(&wait), "{wait}");
    community.share(bo, in_a_ship(&["Area18"])).await;
    community.share(ada, Value::Null).await;
    sleep(Duration::from_secs(wait)).await;
    community.share(ada, in_a_ship(&["Area18"])).await;

    // Many players can share one address, which has an allowance for this alone.
    let from = async |method: &str, path: &str| {
        let bearer = format!("Bearer {}", ada.token);
        let headers = [("x-star-map-api", "1"), ("authorization", &*bearer)];
        let body = (method == "PUT").then(|| json!({ "status": null }));
        let answer = community.send_from("9.9.9.9", method, path, &headers, body);
        answer.await.status
    };
    let mut answered = 0;
    while from("PUT", "/v1/live/status").await == StatusCode::NO_CONTENT {
        answered += 1;
        assert!(answered < 1000, "there is no limit");
    }
    assert!(answered >= 400, "{answered}");
    assert_eq!(from("GET", "/v1/me").await, StatusCode::OK);
    assert_eq!(from("POST", "/v1/live/here").await, StatusCode::OK);
}

/// Read whatever is still to come of what has happened.
pub async fn settled(stream: &mut Stream) {
    while tokio::time::timeout(SECOND * 3, stream.state())
        .await
        .is_ok()
    {}
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn new_places_are_told_together_and_everything_else_soon() {
    let community = Community::new().await;
    let people = community.people(4).await;
    let [ada, bo, cy, di] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di]);
    let (_connected, _) = community.all_in_a_party(&[ada, bo, cy]).await;
    let mut stream = community.watch(ada).await;
    settled(&mut stream).await;
    let places = |state: &Value| {
        let members = state["party"]["members"].as_array().unwrap().clone();
        let places = members.iter().map(|it| it["status"]["place"][0].clone());
        json!(places.collect::<Vec<_>>())
    };

    // One line for all that comes within two seconds of the first.
    let started = Clock::now();
    community.share(bo, in_a_ship(&["Lorville"])).await;
    sleep(SECOND).await;
    community.share(cy, in_a_ship(&["Area18"])).await;
    sleep(SECOND / 2).await;
    community.share(bo, in_a_ship(&["Orison"])).await;
    let state = stream.state().await;
    let waited = started.elapsed();
    assert!(
        (SECOND * 2..SECOND * 2 + SOON).contains(&waited),
        "{waited:?}"
    );
    assert_eq!(places(&state), json!([null, "Orison", "Area18"]));
    stream.is_quiet(SECOND * 5).await;

    // Whatever else happens isn't held up by them, and takes them along.
    community.share(bo, in_a_ship(&["Levski"])).await;
    sleep(SECOND).await;
    let started = Clock::now();
    let coming = community.connect(di).await;
    let state = stream.state().await;
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    assert_eq!(state["online"].as_array().unwrap().len(), 4);
    assert_eq!(places(&state), json!([null, "Levski", "Area18"]));
    stream.is_quiet(SECOND * 5).await;

    // Above all that somebody wants to be seen no longer.
    community.share(cy, in_a_ship(&["Lorville"])).await;
    sleep(SECOND).await;
    let started = Clock::now();
    community.share(bo, Value::Null).await;
    let state = stream.state().await;
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    assert_eq!(places(&state), json!([null, null, "Lorville"]));
    // And who changes their mind in time was never seen.
    community.share(bo, in_a_ship(&["Levski"])).await;
    community.share(bo, Value::Null).await;
    stream.is_quiet(SECOND * 5).await;
    drop(coming);
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn a_busy_party_is_told_every_two_seconds_at_most() {
    let community = Community::new().await;
    let people = community.people(5).await;
    let people: Vec<_> = people.iter().collect();
    let (_connected, _) = community.all_in_a_party(&people).await;
    let mut stream = community.watch(people[0]).await;
    settled(&mut stream).await;
    // Reads all the while, or there would be fewer lines for that reason.
    let reading = tokio::spawn(async move {
        let is_last = |state: &Value| {
            let members = state["party"]["members"].as_array().unwrap();
            let there = members.iter().filter(|it| it["status"]["place"][0] == "7");
            there.count() == 4
        };
        let mut lines = 1;
        while !is_last(&stream.state().await) {
            lines += 1;
        }
        lines
    });
    let started = Clock::now();
    for round in 0..8 {
        for person in &people[1..] {
            let place = round.to_string();
            community.share(person, in_a_ship(&[&place])).await;
            sleep(SECOND / 4).await;
        }
    }
    let lines = reading.await.unwrap();
    let most = started.elapsed().as_secs() / 2 + 1;
    assert!((2..=most).contains(&lines), "{lines} lines");
}

#[tokio::test]
async fn whoever_changes_squads_on_and_on_is_told_to_wait() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let (_connected, _) = community.all_in_a_party(&[ada, bo]).await;
    let red = community.new_squad(ada, "Red").await;
    let mut changes = 0;
    let refused = loop {
        let squad = if changes % 2 == 0 {
            json!(red)
        } else {
            Value::Null
        };
        let answer = community.put_in_squad(bo, bo, squad).await;
        if answer.status != StatusCode::OK {
            break answer;
        }
        changes += 1;
        assert!(changes < 1000, "there is no limit");
    };
    assert!(changes >= 120, "{changes}");
    refused.is_error(429, "rate_limited");
    assert!(refused.text.contains("changed squads"), "{}", refused.text);
    let wait: u64 = refused.header("retry-after").parse().unwrap();
    assert!((1..=5).contains(&wait), "{wait}");
    // The leader can still put things right.
    let answer = community.put_in_squad(ada, bo, json!(red)).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let answer = community.party(bo, "DELETE", "", Value::Null).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
}
