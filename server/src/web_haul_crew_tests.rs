//! Crews as apps and browsers see them: seats, who takes them and what the crew
//! of a part may do.

use super::{super::live::Connected, *};

impl Community {
    async fn seats(&self, by: &Person, haul: &Value, claim: &Value, seats: u32) -> Answer {
        let path = part_of(haul, 0, "seats");
        let body = json!({ "claim": claim, "seats": seats });
        self.ask(by, "PUT", &path, body).await
    }

    async fn take_seat(&self, by: &Person, haul: &Value, role: &str, holder: &Person) -> Answer {
        let path = part_of(haul, 0, "crew");
        let body = json!({ "role": role, "holder": holder.id });
        self.ask(by, "PUT", &path, body).await
    }

    async fn leave_seat(&self, by: &Person, haul: &Value, who: &Person, body: Value) -> Answer {
        let path = part_of(haul, 0, &format!("crew/{}", who.id));
        self.ask(by, "DELETE", &path, body).await
    }
}

impl Answer {
    fn haul(&self) -> Value {
        assert_eq!(self.status, StatusCode::OK, "{}", self.text);
        self.json()
    }
}

fn crew(haul: &Value) -> Vec<(&str, &str, &str)> {
    let crew = haul["parts"][0]["crew"].as_array().unwrap().iter();
    crew.map(|mate| {
        let [id, name, role] = ["id", "name", "role"].map(|key| mate[key].as_str().unwrap());
        (id, name, role)
    })
    .collect()
}

#[tokio::test]
async fn seats_are_offered_taken_and_left_as_agreed() {
    let community = Community::new().await;
    let people = community.people(5).await;
    let [owner, holder, bo, cy, di] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[owner, holder, bo, cy, di]);
    let haul = community
        .post_haul(owner, posted("k", vec![part(false), part(false)]))
        .await;
    let taken = community.claim(holder, &haul, 0).await;
    let claim = taken["parts"][0]["claim"].clone();

    // None at first.
    let refused = community.take_seat(bo, &haul, "loading", holder).await;
    refused.is_error(409, "no_seat");

    // Only the holder offers them, and with the claim.
    for (by, claim, status, code) in [
        (owner, &claim, 403, "not_allowed"),
        (holder, &json!("old"), 409, "part_taken"),
        (bo, &Value::Null, 400, "bad_request"),
    ] {
        let refused = community.seats(by, &haul, claim, 2).await;
        refused.is_error(status, code);
    }
    let refused = community.seats(holder, &haul, &claim, 8).await;
    refused.is_error(400, "bad_request");
    let offered = community.seats(holder, &haul, &claim, 2).await.haul();
    assert_eq!(
        (&offered["version"], &offered["parts"][0]["seats"]),
        (&json!(3), &json!(2))
    );
    assert_eq!(
        community.seats(holder, &haul, &claim, 2).await.haul(),
        offered
    );

    // Whom the player saw has to be who holds the part.
    let refused = community.take_seat(bo, &haul, "loading", owner).await;
    refused.is_error(409, "part_taken");
    let path = part_of(&haul, 1, "crew");
    let body = json!({ "role": "loading", "holder": holder.id });
    let refused = community.ask(bo, "PUT", &path, body).await;
    refused.is_error(409, "part_taken");
    let refused = community.take_seat(holder, &haul, "loading", holder).await;
    refused.is_error(409, "own_part");
    for role in ["", "Loading", "a b", &"a".repeat(33), "é"] {
        let refused = community.take_seat(bo, &haul, role, holder).await;
        refused.is_error(400, "bad_request");
    }

    // Bo and then Cy, and no third one. The claim is theirs to know, too.
    let joined = community
        .take_seat(bo, &haul, "loading", holder)
        .await
        .haul();
    assert_eq!(joined["parts"][0]["claim"], claim);
    assert_eq!(
        community
            .take_seat(bo, &haul, "loading", holder)
            .await
            .haul(),
        joined
    );
    // Which roles there are is for apps to say.
    let full = community
        .take_seat(cy, &haul, "door-gunner-2", holder)
        .await
        .haul();
    let refused = community.take_seat(di, &haul, "escort", holder).await;
    refused.is_error(409, "no_seat");
    let both = [
        (bo.id.as_str(), "player2", "loading"),
        (cy.id.as_str(), "player3", "door-gunner-2"),
    ];
    assert_eq!(crew(&full), both);
    // A new role changes no place in the order, even when all seats are taken.
    let flying = community
        .take_seat(bo, &haul, "flying", holder)
        .await
        .haul();
    assert_eq!(crew(&flying)[0], (bo.id.as_str(), "player2", "flying"));
    assert_eq!(crew(&flying)[1], both[1]);
    assert_eq!(flying["version"], 6);

    // Everybody sees the crew, but only holder and crew the claim.
    for (who, knows) in [
        (holder, true),
        (bo, true),
        (cy, true),
        (owner, false),
        (di, false),
    ] {
        let seen = community.see(who, &haul).await;
        assert_eq!(crew(&seen), crew(&flying));
        let told = if knows { &claim } else { &Value::Null };
        assert_eq!(&seen["parts"][0]["claim"], told);
    }

    // What the list says of it.
    let counts = async |who: &Person| {
        let board = community.board(who).await;
        let open = &board["open"][0];
        [&open["seats"], &open["crewed"], &open["mine"]].map(|it| it.as_u64().unwrap())
    };
    assert_eq!(counts(holder).await, [0, 0, 1]);
    assert_eq!(counts(bo).await, [0, 1, 0]);
    community.seats(holder, &haul, &claim, 5).await.haul();
    assert_eq!(counts(di).await, [3, 0, 0]);
    let refused = community.seats(holder, &haul, &claim, 1).await;
    refused.is_error(409, "seats_taken");

    // The crew marks stops. Nobody else does.
    let progress_at = part_of(&haul, 0, "progress");
    let loaded = progress(&claim, &[true], &[false]);
    let refused = community.ask(di, "PUT", &progress_at, loaded.clone()).await;
    refused.is_error(409, "part_taken");
    community
        .done(cy, "PUT", &progress_at, loaded.clone())
        .await;

    // Leaving is one's own, removing the holder's. Nobody else's.
    for who in [owner, di, cy] {
        let refused = community.leave_seat(who, &haul, bo, Value::Null).await;
        refused.is_error(403, "not_allowed");
    }
    let refused = community
        .leave_seat(bo, &haul, bo, json!({ "claim": "old" }))
        .await;
    refused.is_error(409, "part_taken");
    let left = community
        .leave_seat(bo, &haul, bo, json!({ "claim": claim }))
        .await
        .haul();
    assert_eq!(crew(&left), [both[1]]);
    assert_eq!(left["parts"][0]["claim"], Value::Null);
    let again = community
        .leave_seat(bo, &haul, bo, Value::Null)
        .await
        .haul();
    assert_eq!(again, left);
    community
        .take_seat(bo, &haul, "escort", holder)
        .await
        .haul();

    // Removed: the claim is gone at once, and so is the way back.
    community
        .leave_seat(holder, &haul, cy, Value::Null)
        .await
        .haul();
    let seen = community.see(cy, &haul).await;
    assert_eq!(crew(&seen), [(bo.id.as_str(), "player2", "escort")]);
    assert_eq!(seen["parts"][0]["claim"], Value::Null);
    assert_eq!(seen["parts"][0]["pickups"][0]["done"], true);
    let refused = community.ask(cy, "PUT", &progress_at, loaded).await;
    refused.is_error(409, "part_taken");
    let refused = community.take_seat(cy, &haul, "loading", holder).await;
    refused.is_error(403, "not_allowed");
    assert!(
        refused.json()["message"]
            .as_str()
            .unwrap()
            .contains("removed you"),
        "{}",
        refused.text
    );
    // Leaving on top of it doesn't lift that.
    community
        .leave_seat(cy, &haul, cy, Value::Null)
        .await
        .haul();
    let refused = community.take_seat(cy, &haul, "loading", holder).await;
    refused.is_error(403, "not_allowed");

    // A delivered part takes nobody new.
    let delivered = progress(&claim, &[true], &[true]);
    community.done(bo, "PUT", &progress_at, delivered).await;
    let refused = community.take_seat(di, &haul, "escort", holder).await;
    refused.is_error(409, "no_seat");
    assert_eq!(counts(di).await, [0, 0, 0]);

    // No entries in the log for any of this.
    let path = "/v1/log";
    let log = community.done(owner, "GET", path, Value::Null).await;
    let text = log.to_string();
    assert!(!text.contains("crew") && !text.contains("seat"), "{text}");

    // Nothing of it once the haul is closed.
    community
        .done(
            owner,
            "PUT",
            &of(&haul, "/close"),
            json!({ "outcome": "cancelled" }),
        )
        .await;
    let closed = [
        community.seats(holder, &haul, &claim, 7).await,
        community.take_seat(di, &haul, "escort", holder).await,
        community.leave_seat(bo, &haul, bo, Value::Null).await,
    ];
    for answer in closed {
        answer.is_error(409, "haul_closed");
    }
    assert_eq!(crew(&community.see(bo, &haul).await).len(), 1);
}

#[tokio::test]
async fn free_parts_are_listed_for_apps_and_browsers() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let old = community
        .post_haul(ada, posted("a", vec![part(true), part(false)]))
        .await;
    let new = community
        .post_haul(ada, posted("b", vec![part(false)]))
        .await;
    let listed = |haul: &Value, number: usize, of: usize| {
        json!({
            "haul": haul["id"], "title": "Quartz", "poster": haul["poster"],
            "number": number + 1, "of": of, "part": haul["parts"][number],
        })
    };
    let board = community.board(bo).await;
    let expected = json!({
        "epoch": board["epoch"], "revision": board["revision"],
        "parts": [listed(&new, 0, 1), listed(&old, 1, 2)],
    });
    let path = "/v1/hauls/free-parts";
    assert_eq!(community.done(bo, "GET", path, Value::Null).await, expected);
    let cookie = in_a_browser(&community, 1).await;
    let answer = community
        .send("GET", path, &from_our_page(&cookie), None)
        .await;
    assert_eq!(answer.json(), expected);
    let answer = community.api("GET", path, "nobody", None).await;
    answer.is_error(401, "signed_out");
}

#[tokio::test]
async fn a_browser_offers_and_takes_seats_like_an_app() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let haul = community
        .post_haul(ada, posted("k", vec![part(true)]))
        .await;
    let claim = haul["parts"][0]["claim"].clone();
    let (adas, bos) = (
        in_a_browser(&community, 0).await,
        in_a_browser(&community, 1).await,
    );
    let (adas, bos) = (from_our_page(&adas), from_our_page(&bos));
    let seats = part_of(&haul, 0, "seats");
    let body = json!({ "claim": claim, "seats": 1 });
    let answer = community.send("PUT", &seats, &adas, Some(body)).await;
    answer.haul();
    let path = part_of(&haul, 0, "crew");
    let body = json!({ "role": "escort", "holder": ada.id });
    let answer = community.send("PUT", &path, &bos, Some(body.clone())).await;
    assert_eq!(answer.haul()["parts"][0]["claim"], claim);
    let own = part_of(&haul, 0, &format!("crew/{}", bo.id));
    let answer = community.send("DELETE", &own, &bos, None).await;
    assert_eq!(answer.haul()["parts"][0]["crew"], json!([]));
    // Only from our own page, like everything that changes something.
    let elsewhere = [("cookie", bos[1].1), ("x-star-map-api", "1")];
    let answer = community.send("PUT", &path, &elsewhere, Some(body)).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.text);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_seat_goes_to_one_of_those_who_press_at_once() {
    let (community, people) = crowd(6).await;
    for round in 0..8 {
        let new = posted(&format!("k{round}"), vec![part(true)]);
        let haul = community.post_haul(&people[0], new).await;
        let claim = haul["parts"][0]["claim"].clone();
        community.seats(&people[0], &haul, &claim, 1).await.haul();
        let path = part_of(&haul, 0, "crew");
        let body = json!({ "role": "loading", "holder": people[0].id });
        let requests = people[1..]
            .iter()
            .map(|by| (by.token.clone(), "PUT", path.clone(), body.clone()));
        let answers = at_once(&community, requests.collect()).await;
        let (won, lost): (Vec<_>, Vec<_>) = answers
            .iter()
            .partition(|answer| answer.status == StatusCode::OK);
        assert_eq!((won.len(), lost.len()), (1, 4));
        for answer in lost {
            answer.is_error(409, "no_seat");
        }
        let seen = community.see(&people[0], &haul).await;
        assert_eq!(crew(&seen).len(), 1);
    }
}

#[tokio::test]
async fn the_crew_is_in_the_hauls_party_and_who_was_removed_is_not() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo]);
    let haul = community
        .post_haul(ada, posted("k", vec![part(true)]))
        .await;
    let claim = haul["parts"][0]["claim"].clone();
    community.seats(ada, &haul, &claim, 1).await.haul();
    let mut stream = community.watch(bo).await;
    let _ada: Connected = community.connect(ada).await;
    let path = of(&haul, "/party");
    community.done(ada, "POST", &path, Value::Null).await;
    let refused = community.ask(bo, "POST", &path, Value::Null).await;
    refused.is_error(403, "not_allowed");

    community.take_seat(bo, &haul, "escort", ada).await.haul();
    let told = async |stream: &mut Stream, count: usize| {
        let reading = async {
            loop {
                let state = stream.state().await;
                if state["haul_parties"].as_array().unwrap().len() == count {
                    return;
                }
            }
        };
        timeout(SECOND * 60, reading).await.expect("never told");
    };
    told(&mut stream, 1).await;
    community
        .leave_seat(ada, &haul, bo, Value::Null)
        .await
        .haul();
    told(&mut stream, 0).await;
    let refused = community.ask(bo, "POST", &path, Value::Null).await;
    refused.is_error(403, "not_allowed");
}
