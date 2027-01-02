//! Hauls as apps and browsers see them, and what the live connection tells of
//! them. Limits, deleted accounts and restores have tests at the database.

#[path = "web_haul_crew_tests.rs"]
mod crew;
#[path = "web_haul_party_tests.rs"]
mod party;

use tokio::time::{Instant as Clock, sleep};

use super::{
    live::{GRACE, Person, SECOND, Stream, sorted},
    *,
};

/// The delay within which changes are told together, and some more.
const SOON: Duration = Duration::from_millis(500);

fn stop(id: &str, name: &str, cargo: Value) -> Value {
    json!({ "place": { "id": id, "name": name }, "cargo": cargo, "boxes": [], "done": false })
}

fn quartz(amount: Value) -> Value {
    json!([{ "commodity": "Quartz", "amount": amount }])
}

fn part(mine: bool) -> Value {
    json!({
        "pickups": [stop("area18", "Area18", quartz(json!(8)))],
        "deliveries": [stop("lorville", "Lorville", quartz(json!(8)))],
        "mine": mine,
    })
}

fn posted(key: &str, parts: Vec<Value>) -> Value {
    json!({ "key": key, "title": "Quartz", "note": null, "contract": null, "parts": parts })
}

/// An address below that of a haul.
fn of(haul: &Value, rest: &str) -> String {
    format!("/v1/hauls/{}{rest}", haul["id"].as_str().unwrap())
}

fn part_of(haul: &Value, number: usize, rest: &str) -> String {
    let part = haul["parts"][number]["id"].as_str().unwrap();
    of(haul, &format!("/parts/{part}/{rest}"))
}

impl Community {
    async fn ask(&self, by: &Person, method: &str, path: &str, body: Value) -> Answer {
        let body = (!body.is_null()).then_some(body);
        self.api(method, path, &by.token, body).await
    }

    /// The same, where nothing may go wrong.
    async fn done(&self, by: &Person, method: &str, path: &str, body: Value) -> Value {
        let answer = self.ask(by, method, path, body).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.text);
        answer.json()
    }

    async fn post_haul(&self, by: &Person, haul: Value) -> Value {
        let answer = self.ask(by, "POST", "/v1/hauls", haul).await;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
        answer.json()
    }

    async fn claim(&self, by: &Person, haul: &Value, part: usize) -> Value {
        let path = part_of(haul, part, "claim");
        self.done(by, "POST", &path, Value::Null).await
    }

    async fn try_claim(&self, by: &Person, haul: &Value, part: usize) -> Answer {
        let path = part_of(haul, part, "claim");
        self.ask(by, "POST", &path, Value::Null).await
    }

    /// The haul as it is now.
    async fn see(&self, by: &Person, haul: &Value) -> Value {
        self.done(by, "GET", &of(haul, ""), Value::Null).await
    }

    async fn board(&self, by: &Person) -> Value {
        self.done(by, "GET", "/v1/hauls", Value::Null).await
    }

    async fn revision(&self, by: &Person) -> u64 {
        self.board(by).await["revision"].as_u64().unwrap()
    }

    async fn give_rank(&self, owner: &Person, to: &Person, rank: &str) {
        let path = format!("/v1/accounts/{}/rank", to.id);
        let answer = self.ask(owner, "PUT", &path, json!({ "rank": rank })).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    }
}

fn progress(claim: &Value, pickups: &[bool], deliveries: &[bool]) -> Value {
    json!({ "claim": claim, "pickups": pickups, "deliveries": deliveries })
}

#[tokio::test]
async fn a_haul_is_posted_flown_and_closed_as_agreed() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let person = |who: &Person, name: &str| json!({ "id": who.id, "name": name });
    let empty = community.board(ada).await;
    // The same in all answers.
    let epoch = empty["epoch"].clone();
    assert_eq!(epoch.as_str().unwrap().len(), 32);
    let listed = |revision: u64, open: &[Value], closed: &[Value]| {
        json!({
            "epoch": epoch, "revision": revision, "open": open, "closed": closed,
        })
    };
    assert_eq!(empty, listed(1, &[], &[]));

    let before = community.app.now();
    let boxed = json!({
        "place": { "id": "area18", "name": " Area\u{202e}18\n" },
        "cargo": [{ "commodity": "Quartz ", "amount": 40 }],
        "boxes": [{ "size": 32, "count": 1 }, { "size": 8, "count": 1 }],
        // Only counts in a part that the poster flies.
        "done": true,
        "reward": 99,
    });
    let clean = |done: bool| {
        json!({
            "place": { "id": "area18", "name": "Area18" },
            "cargo": [{ "commodity": "Quartz", "amount": 40 }],
            "boxes": [{ "size": 32, "count": 1 }, { "size": 8, "count": 1 }],
            "done": done,
        })
    };
    let lorville = stop("lorville", "Lorville", quartz(json!(40)));
    let sent = json!({
        "key": "k-1", "title": " Quartz\u{200b} for  Hurston ", "note": "Bring a\nlarge ship",
        "contract": { "id": "c-1", "definition": null }, "balance": 123_456,
        "parts": [
            { "pickups": [boxed], "deliveries": [lorville], "mine": true, "ship": "Hull C" },
            { "pickups": [boxed], "deliveries": [lorville], "mine": false },
        ],
    });
    let haul = community.post_haul(ada, sent.clone()).await;
    let claim = haul["parts"][0]["claim"].clone();
    let expected = json!({
        "epoch": epoch, "id": haul["id"], "version": 1, "title": "Quartz for Hurston",
        "note": "Bring a large ship", "contract": { "id": "c-1", "definition": null },
        "poster": person(ada, "player0"), "posted_at": haul["posted_at"], "closed_at": null,
        "outcome": null,
        "parts": [
            { "id": haul["parts"][0]["id"], "holder": person(ada, "player0"), "claim": claim,
              "pickups": [clean(true)], "deliveries": [lorville], "seats": 0, "crew": [] },
            { "id": haul["parts"][1]["id"], "holder": null, "claim": null,
              "pickups": [clean(false)], "deliveries": [lorville], "seats": 0, "crew": [] },
        ],
    });
    assert_eq!(haul, expected);
    assert!(claim.as_str().unwrap().len() > 20);
    assert!((before..=community.app.now()).contains(&haul["posted_at"].as_u64().unwrap()));
    // Sent once more, because the answer was lost.
    let again = community.done(ada, "POST", "/v1/hauls", sent.clone()).await;
    assert_eq!(again, expected);

    let summary = |counts: [u32; 3], mine: u32, version: u32| {
        let [free, picked_up, delivered] = counts;
        json!({
            "id": haul["id"], "version": version, "title": "Quartz for Hurston",
            "poster": person(ada, "player0"), "posted_at": haul["posted_at"], "closed_at": null,
            "outcome": null, "scu": 80,
            "from": [{ "id": "area18", "name": "Area18" }],
            "to": [{ "id": "lorville", "name": "Lorville" }],
            "parts": 2, "free": free, "picked_up": picked_up, "delivered": delivered,
            "mine": mine, "seats": 0, "crewed": 0,
        })
    };
    let board = community.board(ada).await;
    let expected_board = listed(2, &[summary([1, 1, 0], 1, 1)], &[]);
    assert_eq!(board, expected_board);

    // Bo takes the other part. Nobody else is told the claim.
    let taken = community.claim(bo, &haul, 1).await;
    let theirs = taken["parts"][1]["claim"].clone();
    assert!(theirs.is_string() && theirs != claim);
    let mut expected = expected;
    expected["version"] = json!(2);
    expected["parts"][1]["holder"] = person(bo, "player1");
    let mut to_bo = expected.clone();
    to_bo["parts"][0]["claim"] = Value::Null;
    to_bo["parts"][1]["claim"] = theirs.clone();
    assert_eq!(taken, to_bo);
    let seen = community.see(ada, &haul);
    assert_eq!(seen.await, expected);
    let mut to_cy = to_bo.clone();
    to_cy["parts"][1]["claim"] = Value::Null;
    let seen = community.see(cy, &haul);
    assert_eq!(seen.await, to_cy);

    // Once more is the same claim, and nothing new.
    assert_eq!(community.claim(bo, &haul, 1).await, to_bo);
    let refused = community.try_claim(cy, &haul, 1);
    refused.await.is_error(409, "part_taken");
    let expected_board = listed(3, &[summary([0, 1, 0], 0, 2)], &[]);
    assert_eq!(community.board(cy).await, expected_board);

    // The haul closes with its last stop. Undoing one works until then.
    let own = part_of(&haul, 0, "progress");
    let other = part_of(&haul, 1, "progress");
    for (by, path, claim, done, version) in [
        (bo, &other, &theirs, [true, true], 3),
        (bo, &other, &theirs, [true, true], 3),
        (bo, &other, &theirs, [true, false], 4),
        (ada, &own, &claim, [false, true], 5),
        (bo, &other, &theirs, [true, true], 6),
    ] {
        let body = progress(claim, &done[..1], &done[1..]);
        let seen = community.done(by, "PUT", path, body).await;
        assert_eq!(seen["version"], version);
        assert_eq!(seen["epoch"], epoch);
        assert_eq!(seen["closed_at"], Value::Null);
        let number = usize::from(by.id == bo.id);
        assert_eq!(seen["parts"][number]["pickups"][0]["done"], done[0]);
        assert_eq!(seen["parts"][number]["deliveries"][0]["done"], done[1]);
    }
    let last = progress(&claim, &[true], &[true]);
    let closed = community.done(ada, "PUT", &own, last.clone()).await;
    assert_eq!(closed["version"], 7);
    assert_eq!(closed["epoch"], epoch);
    assert_eq!(closed["outcome"], "delivered");
    assert!(closed["closed_at"].as_u64().unwrap() >= haul["posted_at"].as_u64().unwrap());
    // The answer to that may be lost as well.
    let revision = community.revision(ada).await;
    assert_eq!(community.done(ada, "PUT", &own, last).await, closed);
    let close = of(&haul, "/close");
    let other_way = json!({ "outcome": "cancelled" });
    assert_eq!(community.done(ada, "PUT", &close, other_way).await, closed);
    assert_eq!(community.done(ada, "POST", "/v1/hauls", sent).await, closed);

    // Nothing else can be done with it.
    for (by, method, path, body) in [
        (ada, "PUT", &own, progress(&claim, &[true], &[false])),
        (cy, "PUT", &own, progress(&claim, &[true], &[true])),
        (cy, "POST", &part_of(&haul, 0, "claim"), Value::Null),
        (ada, "POST", &part_of(&haul, 0, "claim"), Value::Null),
        (ada, "DELETE", &part_of(&haul, 0, "claim"), Value::Null),
        (ada, "DELETE", &part_of(&haul, 1, "claim"), Value::Null),
    ] {
        let answer = community.ask(by, method, path, body).await;
        answer.is_error(409, "haul_closed");
    }
    let board = community.board(bo).await;
    let mut expected = summary([0, 0, 2], 1, 7);
    expected["outcome"] = json!("delivered");
    expected["closed_at"] = closed["closed_at"].clone();
    let expected = listed(revision, &[], &[expected]);
    assert_eq!(board, expected);
}

#[tokio::test]
async fn who_may_do_what_with_the_hauls_of_others() {
    let community = Community::new().await;
    let people = community.people(5).await;
    let [owner, officer, poster, holder, other] = &people[..] else {
        panic!()
    };
    community.give_rank(owner, officer, "officer").await;
    let cancelled = json!({ "outcome": "cancelled" });
    // Who, whether they may free the part, and whether they may close the haul.
    for (number, (by, frees, closes)) in [
        (owner, true, true),
        (officer, true, true),
        (poster, true, true),
        (holder, true, false),
        (other, false, false),
    ]
    .into_iter()
    .enumerate()
    {
        let new = posted(&format!("k{number}"), vec![part(false), part(false)]);
        let haul = community.post_haul(poster, new).await;
        let taken = community.claim(holder, &haul, 0).await;
        let claim = &taken["parts"][0]["claim"];
        let path = part_of(&haul, 0, "progress");
        let begun = progress(claim, &[true], &[false]);
        // Only the one who has the part says how it is going.
        if by.id != holder.id {
            let answer = community.ask(by, "PUT", &path, begun.clone()).await;
            answer.is_error(409, "part_taken");
        }
        let before = community.done(holder, "PUT", &path, begun).await;
        let path = part_of(&haul, 0, "claim");
        let answer = community.ask(by, "DELETE", &path, Value::Null).await;
        if frees {
            let after = answer.json();
            assert_eq!(after["parts"][0]["holder"], Value::Null);
            assert_eq!(after["parts"][0]["claim"], Value::Null);
            assert_eq!(after["parts"][0]["pickups"][0]["done"], false);
            assert_eq!(after["version"], 4);
            assert_eq!(after["epoch"], haul["epoch"]);
            // Nobody has it any more, so there is nothing to change.
            let again = community.ask(by, "DELETE", &path, Value::Null).await;
            assert_eq!((again.status, again.json()), (StatusCode::OK, after));
        } else {
            answer.is_error(403, "not_allowed");
            let after = community.see(holder, &haul);
            assert_eq!(after.await, before);
        }
        let close = of(&haul, "/close");
        let answer = community.ask(by, "PUT", &close, cancelled.clone()).await;
        if closes {
            let closed = answer.json();
            assert_eq!(closed["outcome"], "cancelled");
            assert_eq!(closed["epoch"], haul["epoch"]);
        } else {
            answer.is_error(403, "not_allowed");
            community
                .done(poster, "PUT", &close, cancelled.clone())
                .await;
            // Nor does it tell them that it is closed already.
            let answer = community.ask(by, "PUT", &close, cancelled.clone()).await;
            answer.is_error(403, "not_allowed");
        }
    }

    // What members do with the hauls of others is in the log, and what they post.
    let log = community.done(owner, "GET", "/v1/log", Value::Null).await;
    let entries = log["entries"].as_array().unwrap().iter();
    let entries: Vec<_> = entries
        .filter(|entry| {
            !["joined", "invite_made", "owner_made"].contains(&entry["kind"].as_str().unwrap())
        })
        .map(|entry| {
            let who = |key: &str| entry[key].as_str().unwrap_or("-").to_owned();
            format!(
                "{} {} {} {}",
                who("kind"),
                who("actor"),
                who("subject"),
                entry["detail"]
            )
        })
        .collect();
    let closed = r#"{"outcome":"cancelled","title":"Quartz"}"#;
    let title = r#"{"title":"Quartz"}"#;
    let expected = [
        format!("haul_posted player2 - {title}"),
        format!("haul_posted player2 - {title}"),
        format!("part_freed player2 player3 {title}"),
        format!("haul_posted player2 - {title}"),
        format!("haul_closed player1 player2 {closed}"),
        format!("part_freed player1 player3 {title}"),
        format!("haul_posted player2 - {title}"),
        format!("haul_closed player0 player2 {closed}"),
        format!("part_freed player0 player3 {title}"),
        format!("haul_posted player2 - {title}"),
        r#"rank_given player0 player1 {"from":"Member","to":"Officer"}"#.into(),
    ];
    assert_eq!(entries, expected);
}

#[tokio::test]
async fn a_claim_that_is_over_changes_nothing() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let haul = community
        .post_haul(ada, posted("k", vec![part(false)]))
        .await;
    let path = part_of(&haul, 0, "claim");
    let old = community.claim(bo, &haul, 0).await["parts"][0]["claim"].clone();
    let body = json!({ "claim": old });
    let freed = community.done(bo, "DELETE", &path, body.clone()).await;
    assert_eq!(freed["parts"][0]["holder"], Value::Null);
    // Also while nobody has it.
    let answer = community.ask(bo, "DELETE", &path, body.clone()).await;
    answer.is_error(409, "part_taken");
    let taken = community.claim(cy, &haul, 0).await;
    let new = taken["parts"][0]["claim"].clone();
    let revision = community.revision(ada).await;
    let report = part_of(&haul, 0, "progress");
    for by in [ada, bo, cy] {
        for claim in [&old, &json!("")] {
            let answer = community.ask(by, "DELETE", &path, json!({ "claim": claim }));
            answer.await.is_error(409, "part_taken");
            let answer = community.ask(by, "PUT", &report, progress(claim, &[true], &[true]));
            answer.await.is_error(409, "part_taken");
        }
    }
    // Nor does it help to know the claim of somebody else.
    let answer = community.ask(bo, "PUT", &report, progress(&new, &[true], &[true]));
    answer.await.is_error(409, "part_taken");
    assert_eq!(community.revision(ada).await, revision);
    let seen = community.see(cy, &haul).await;
    assert_eq!(seen, taken);

    // Taking it again after giving it back is another claim.
    community
        .done(cy, "DELETE", &path, json!({ "claim": new }))
        .await;
    let again = community.claim(cy, &haul, 0).await;
    assert_ne!(again["parts"][0]["claim"], new);
    // Without a claim it is whoever has it then.
    let freed = community.done(ada, "DELETE", &path, json!({})).await;
    assert_eq!(freed["parts"][0]["holder"], Value::Null);
}

#[tokio::test]
async fn hauls_are_checked() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let good = || posted("k", vec![part(false)]);
    let with = |path: &str, value: Value| {
        let mut haul = good();
        *haul.pointer_mut(path).unwrap() = value;
        haul
    };
    let many = |count: usize, item: Value| json!(vec![item; count]);
    let (pickup, place) = ("/parts/0/pickups/0", "/parts/0/pickups/0/place");
    let at_pickup = |rest: &str, value| with(&format!("{pickup}/{rest}"), value);
    let at_cargo = |rest: &str, value| at_pickup(&format!("cargo/0/{rest}"), value);
    let boxes =
        |size: i64, count: i64| at_pickup("boxes", json!([{ "size": size, "count": count }]));
    let a_stop = stop("a", "A", json!([]));
    let contract = |id: &str, definition: Value| {
        with("/contract", json!({ "id": id, "definition": definition }))
    };
    let bad = [
        json!(null),
        json!([]),
        json!({}),
        with("/key", json!("")),
        with("/key", json!("a b")),
        with("/key", json!("x".repeat(81))),
        with("/key", json!(1)),
        with("/title", json!(" \u{200b}\n")),
        with("/title", json!("x".repeat(101))),
        with("/note", json!("x".repeat(201))),
        contract("", json!(null)),
        contract(&"x".repeat(101), json!(null)),
        contract("c", json!("x".repeat(201))),
        with("/parts", json!([])),
        with("/parts", many(51, part(false))),
        with("/parts/0/pickups", many(13, a_stop.clone())),
        with("/parts/0/deliveries", many(13, a_stop.clone())),
        with(
            "/parts/0",
            json!({ "pickups": [], "deliveries": [], "mine": true }),
        ),
        with("/parts/0/mine", json!("yes")),
        with(place, json!({ "id": "", "name": "A" })),
        with(place, json!({ "id": "Area18", "name": "A" })),
        with(place, json!({ "id": "a/b", "name": "A" })),
        with(place, json!({ "id": "a".repeat(81), "name": "A" })),
        with(place, json!({ "id": "a", "name": "\u{202e}" })),
        with(place, json!({ "id": "a", "name": "x".repeat(81) })),
        with(place, json!({ "id": "a" })),
        at_pickup("cargo", many(13, quartz(json!(1))[0].clone())),
        at_cargo("commodity", json!("")),
        at_cargo("commodity", json!("x".repeat(81))),
        at_cargo("amount", json!(0)),
        at_cargo("amount", json!(-1)),
        at_cargo("amount", json!(1.5)),
        at_cargo("amount", json!(100_001)),
        at_cargo("amount", json!("8")),
        boxes(3, 1),
        boxes(0, 1),
        boxes(8, 0),
        boxes(8, 10_001),
        at_pickup("boxes", many(13, json!({ "size": 1, "count": 1 }))),
    ];
    for haul in bad {
        let text = haul.to_string();
        let answer = community.api("POST", "/v1/hauls", &ada.token, Some(haul));
        let answer = answer.await;
        assert_eq!(answer.status.as_u16(), 400, "{text}");
        answer.is_error(400, "bad_request");
    }
    assert_eq!(community.revision(ada).await, 1);

    // As much of everything as there may be, and as little.
    let full = |mine: bool| {
        let mut stops = Vec::new();
        for number in 0..12 {
            let mut stop = stop(&format!("place-{number}"), &"é".repeat(80), json!([]));
            stop["cargo"] = many(12, quartz(json!(100_000))[0].clone());
            stop["boxes"] = many(12, json!({ "size": 32, "count": 10_000 }));
            stops.push(stop);
        }
        json!({ "pickups": stops, "deliveries": stops, "mine": mine })
    };
    let mut largest = posted(&"k".repeat(80), vec![full(true), full(false)]);
    largest["title"] = json!("é".repeat(100));
    largest["note"] = json!("é".repeat(200));
    largest["contract"] = json!({ "id": "c".repeat(100), "definition": "d".repeat(200) });
    let haul = community.post_haul(ada, largest).await;
    assert_eq!(haul["note"], "é".repeat(200));
    let mut smallest = posted("k2", vec![]);
    let place = json!({ "place": { "id": "a", "name": "A" } });
    smallest["parts"] = json!([{ "pickups": [], "deliveries": [place] }]);
    smallest["note"] = json!(" \u{200b}");
    let haul = community.post_haul(ada, smallest).await;
    assert_eq!(haul["note"], Value::Null);
    let delivery = &haul["parts"][0]["deliveries"][0];
    assert_eq!(*delivery, stop("a", "A", json!([])));
    let board = community.board(ada).await;
    assert_eq!(board["open"][0]["scu"], Value::Null);
    assert_eq!(board["open"][0]["from"], json!([]));
    assert_eq!(board["open"][1]["scu"], 2 * 12 * 12 * 100_000);
    let from = board["open"][1]["from"].as_array().unwrap();
    assert_eq!((from.len(), &from[5]["id"]), (6, &json!("place-5")));

    // One amount that isn't known is enough for that. Pickups don't count.
    let mut unknown = posted("k3", vec![part(false), part(false)]);
    unknown["parts"][1]["pickups"][0]["cargo"][0]["amount"] = json!(null);
    community.post_haul(ada, unknown.clone()).await;
    assert_eq!(community.board(ada).await["open"][0]["scu"], 16);
    unknown["key"] = json!("k4");
    unknown["parts"][1]["deliveries"][0]["cargo"][0]["amount"] = json!(null);
    community.post_haul(ada, unknown).await;
    assert_eq!(community.board(ada).await["open"][0]["scu"], Value::Null);
}

#[tokio::test]
async fn other_requests_about_hauls_are_checked_too() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let two = json!({
        "pickups": [stop("a", "A", json!([])), stop("b", "B", json!([]))],
        "deliveries": [stop("c", "C", json!([]))], "mine": true,
    });
    let haul = community.post_haul(ada, posted("k", vec![two])).await;
    let other = community
        .post_haul(ada, posted("k2", vec![part(true)]))
        .await;
    let claim = &haul["parts"][0]["claim"];
    let report = part_of(&haul, 0, "progress");
    let path = part_of(&haul, 0, "claim");
    let close = of(&haul, "/close");
    for (method, path, body) in [
        ("PUT", &report, progress(claim, &[true], &[true])),
        ("PUT", &report, progress(claim, &[true; 3], &[true])),
        ("PUT", &report, progress(claim, &[true; 2], &[])),
        (
            "PUT",
            &report,
            json!({ "claim": claim, "pickups": [true, true] }),
        ),
        (
            "PUT",
            &report,
            json!({ "claim": claim, "pickups": [1, 1], "deliveries": [1] }),
        ),
        ("PUT", &close, json!({ "outcome": "lost" })),
        ("PUT", &close, json!({})),
        ("PUT", &close, Value::Null),
        ("DELETE", &path, json!([1])),
        ("DELETE", &path, json!({ "claim": 1 })),
    ] {
        let answer = community.ask(ada, method, path, body).await;
        answer.is_error(400, "bad_request");
    }
    // A part belongs to its own haul only.
    let strange = json!({ "id": haul["id"], "parts": other["parts"] });
    let nothing = json!({ "id": "nothing", "parts": haul["parts"] });
    let one = progress(claim, &[true, true], &[true]);
    for haul in [strange, nothing] {
        for (method, path, body) in [
            ("POST", part_of(&haul, 0, "claim"), Value::Null),
            ("DELETE", part_of(&haul, 0, "claim"), Value::Null),
            ("PUT", part_of(&haul, 0, "progress"), one.clone()),
        ] {
            let answer = community.ask(ada, method, &path, body).await;
            answer.is_error(404, "not_found");
        }
    }
    for (method, path, body) in [
        ("GET", "/v1/hauls/nothing", Value::Null),
        ("GET", "/v1/hauls/%ff", Value::Null),
        (
            "PUT",
            "/v1/hauls/nothing/close",
            json!({ "outcome": "cancelled" }),
        ),
        ("DELETE", "/v1/hauls", Value::Null),
        ("PUT", "/v1/hauls/nothing", Value::Null),
    ] {
        let answer = community.ask(ada, method, path, body).await;
        answer.is_error(404, "not_found");
    }
    let seen = community.see(ada, &haul).await;
    assert_eq!(seen, haul);

    // One that was flown before it was posted is closed at once.
    let mut flown = posted("k3", vec![part(true)]);
    flown["parts"][0]["pickups"][0]["done"] = json!(true);
    flown["parts"][0]["deliveries"][0]["done"] = json!(true);
    let flown = community.post_haul(ada, flown).await;
    assert_eq!(
        (&flown["outcome"], &flown["version"]),
        (&json!("delivered"), &json!(1))
    );
    // A part without pickups is on its way once somebody has it.
    let mut one_way = posted("k4", vec![part(false)]);
    one_way["parts"][0]["pickups"] = json!([]);
    let one_way = community.post_haul(ada, one_way).await;
    let counts = async || {
        let board = community.board(ada).await;
        ["free", "picked_up", "delivered"].map(|count| board["open"][0][count].as_u64().unwrap())
    };
    assert_eq!(counts().await, [1, 0, 0]);
    community.claim(ada, &one_way, 0).await;
    assert_eq!(counts().await, [0, 1, 0]);
}

#[tokio::test]
async fn only_hauls_may_be_large() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let sized = |bytes: usize| {
        let mut haul = posted("k", vec![part(true)]);
        haul["filler"] = json!("");
        let missing = bytes - haul.to_string().len();
        haul["filler"] = json!("x".repeat(missing));
        haul
    };
    let large = community.ask(ada, "POST", "/v1/hauls", sized(128 * 1024 + 1));
    large.await.is_error(400, "bad_request");
    let haul = community.post_haul(ada, sized(128 * 1024)).await;
    let filler = "x".repeat(BODY_LIMIT);
    let claim = &haul["parts"][0]["claim"];
    let mut report = progress(claim, &[true], &[false]);
    report["filler"] = json!(filler);
    for (method, path, body) in [
        ("PUT", part_of(&haul, 0, "progress"), report),
        (
            "DELETE",
            part_of(&haul, 0, "claim"),
            json!({ "claim": claim, "filler": filler }),
        ),
        (
            "PUT",
            of(&haul, "/close"),
            json!({ "outcome": "cancelled", "filler": filler }),
        ),
    ] {
        let answer = community.ask(ada, method, &path, body).await;
        answer.is_error(400, "bad_request");
    }
    let seen = community.see(ada, &haul).await;
    assert_eq!(seen, haul);
}

/// The cookie of a browser in which one of `people` is signed in.
async fn in_a_browser(community: &Community, number: usize) -> String {
    let now = community.app.now();
    let player = crate::discord::Player {
        id: format!("9000{number}"),
        name: format!("player{number}"),
    };
    let signing_in = move |database: &mut Database| {
        let (secret, _) = database.sign_in_on_web(&player, None, None, now)?;
        Ok(secret)
    };
    let secret = community.app.store().run(signing_in).await.unwrap();
    format!("{WEB_COOKIE}={secret}")
}

/// What a browser sends along from the community's own page.
fn from_our_page(cookie: &str) -> [(&'static str, &str); 4] {
    [
        ("x-star-map-api", "1"),
        ("cookie", cookie),
        ("origin", PUBLIC_URL),
        ("sec-fetch-site", "same-origin"),
    ]
}

#[tokio::test]
async fn a_browser_flies_hauls_like_an_app_but_posts_none() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let haul = community
        .post_haul(ada, posted("k", vec![part(false), part(false)]))
        .await;
    let (adas, bos) = (
        in_a_browser(&community, 0).await,
        in_a_browser(&community, 1).await,
    );
    let (adas, bos) = (from_our_page(&adas), from_our_page(&bos));
    let answer = community.send("GET", "/v1/hauls", &bos, None).await;
    assert_eq!(answer.json(), community.board(bo).await);

    let new = posted("k2", vec![part(true)]);
    let answer = community.send("POST", "/v1/hauls", &bos, Some(new)).await;
    answer.is_error(403, "not_allowed");
    assert!(
        answer
            .text
            .contains("can only be posted in Star Map Companion")
    );
    assert_eq!(community.see(ada, &haul).await, haul);

    // Whatever is done there is the same for the app of that player.
    let claim = part_of(&haul, 0, "claim");
    let answer = community.send("POST", &claim, &bos, None).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let claimed = answer.json();
    assert_eq!(claimed, community.see(bo, &haul).await);
    assert_eq!(claimed["parts"][0]["holder"]["id"], json!(bo.id));
    let secret = &claimed["parts"][0]["claim"];
    assert!(secret.is_string());
    assert_eq!(community.claim(bo, &haul, 0).await, claimed);
    // Who has a part is told to all, and what proves it to nobody else.
    let answer = community.send("GET", &of(&haul, ""), &adas, None).await;
    assert_eq!(answer.json()["parts"][0]["claim"], Value::Null);
    let answer = community.send("POST", &claim, &adas, None).await;
    answer.is_error(409, "part_taken");

    let told = part_of(&haul, 0, "progress");
    let loaded = progress(secret, &[true], &[false]);
    let answer = community
        .send("PUT", &told, &adas, Some(loaded.clone()))
        .await;
    answer.is_error(409, "part_taken");
    let answer = community.send("PUT", &told, &bos, Some(loaded)).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let loaded = answer.json();
    assert_eq!(loaded["parts"][0]["pickups"][0]["done"], json!(true));
    assert_eq!(loaded, community.see(bo, &haul).await);

    // Only the poster, or whoever may look after hauls, does this to others.
    let cancelled = json!({ "outcome": "cancelled" });
    let close = of(&haul, "/close");
    let answer = community
        .send("PUT", &close, &bos, Some(cancelled.clone()))
        .await;
    answer.is_error(403, "not_allowed");
    community.claim(ada, &haul, 1).await;
    let answer = community
        .send("DELETE", &part_of(&haul, 1, "claim"), &bos, None)
        .await;
    answer.is_error(403, "not_allowed");
    let answer = community.send("DELETE", &claim, &adas, None).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(answer.json()["parts"][0]["holder"], Value::Null);
    let answer = community.send("PUT", &close, &adas, Some(cancelled)).await;
    assert_eq!(answer.json()["outcome"], json!("cancelled"));
    let answer = community.send("POST", &claim, &bos, None).await;
    answer.is_error(409, "haul_closed");
}

#[tokio::test]
async fn whoever_says_what_they_looked_at_undoes_nothing_newer() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let mut two_stops = part(false);
    two_stops["pickups"] = json!([
        stop("area18", "Area18", quartz(json!(8))),
        stop("orison", "Orison", quartz(json!(8))),
    ]);
    let haul = community
        .post_haul(ada, posted("k", vec![two_stops, part(false)]))
        .await;
    let old = community.claim(bo, &haul, 0).await;
    let claim = &old["parts"][0]["claim"];
    let path = part_of(&haul, 0, "progress");
    let seen = |haul: &Value, pickups: &[bool]| {
        let mut sent = progress(claim, pickups, &[false]);
        sent["version"] = haul["version"].clone();
        sent
    };
    // The app marks one stop, without saying what it goes by.
    let marked = progress(claim, &[true, false], &[false]);
    let now = community.done(bo, "PUT", &path, marked).await;
    // A page that hasn't seen that marks the other.
    let sent = seen(&old, &[false, true]);
    let answer = community.ask(bo, "PUT", &path, sent).await;
    answer.is_error(409, "haul_changed");
    assert_eq!(community.see(bo, &haul).await, now);
    let sent = seen(&now, &[true, true]);
    let both = community.done(bo, "PUT", &path, sent.clone()).await;
    assert_eq!(both["parts"][0]["pickups"][0]["done"], json!(true));
    assert_eq!(both["parts"][0]["pickups"][1]["done"], json!(true));
    // Sent again after a lost answer: that is how it is, so nothing is wrong.
    assert_eq!(community.done(bo, "PUT", &path, sent).await, both);

    // Meanwhile somebody else has the part that was to be freed.
    let claimed = community.claim(bo, &haul, 1).await;
    let path = part_of(&haul, 1, "claim");
    community.done(bo, "DELETE", &path, Value::Null).await;
    let taken = community.claim(cy, &haul, 1).await;
    let freeing = |haul: &Value| json!({ "version": haul["version"] });
    let answer = community.ask(ada, "DELETE", &path, freeing(&claimed)).await;
    answer.is_error(409, "haul_changed");
    assert_eq!(community.see(cy, &haul).await, taken);
    let freed = community.done(ada, "DELETE", &path, freeing(&taken)).await;
    assert_eq!(freed["parts"][1]["holder"], Value::Null);
}

#[tokio::test]
async fn hauls_are_only_changed_from_our_own_page() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let haul = community
        .post_haul(ada, posted("k", vec![part(true), part(false)]))
        .await;
    let cookie = in_a_browser(&community, 0).await;
    let (api, cookie) = (("x-star-map-api", "1"), ("cookie", &*cookie));
    let origin = ("origin", PUBLIC_URL);
    let elsewhere = [
        vec![api, cookie],
        vec![api, cookie, ("origin", "https://example.org")],
        vec![api, cookie, ("origin", "null")],
        vec![api, cookie, origin, ("sec-fetch-site", "same-site")],
        vec![api, cookie, origin, ("sec-fetch-site", "cross-site")],
    ];
    let claim = &haul["parts"][0]["claim"];
    let changes = [
        ("POST", "/v1/hauls".into(), posted("k2", vec![part(true)])),
        ("POST", part_of(&haul, 1, "claim"), Value::Null),
        ("DELETE", part_of(&haul, 0, "claim"), Value::Null),
        (
            "PUT",
            part_of(&haul, 0, "progress"),
            progress(claim, &[true], &[true]),
        ),
        (
            "PUT",
            of(&haul, "/close"),
            json!({ "outcome": "cancelled" }),
        ),
    ];
    for (method, path, body) in &changes {
        let body = (!body.is_null()).then(|| body.clone());
        for headers in &elsewhere {
            let answer = community.send(method, path, headers, body.clone()).await;
            answer.is_error(401, "signed_out");
        }
        for token in ["", STATE] {
            let answer = community.api(method, path, token, body.clone()).await;
            answer.is_error(401, "signed_out");
        }
        // A form on any page can send a request, but not with this header.
        let answer = community.send(method, path, &[cookie, origin], body).await;
        answer.is_error(400, "bad_request");
    }
    for path in ["/v1/hauls".to_owned(), of(&haul, "")] {
        let answer = community.api("GET", &path, STATE, None).await;
        answer.is_error(401, "signed_out");
    }
    assert_eq!(community.see(ada, &haul).await, haul);
}

#[tokio::test]
async fn a_browser_and_an_app_share_one_allowance() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let haul = community
        .post_haul(ada, posted("k", vec![part(false)]))
        .await;
    let path = part_of(&haul, 0, "claim");
    let cookie = in_a_browser(&community, 0).await;
    let browser = from_our_page(&cookie);
    let started = Clock::now();
    let (mut changes, mut refused) = (0, 0);
    // Turn and turn about, until both have been refused.
    while refused < 2 {
        let method = if changes % 2 == 0 { "POST" } else { "DELETE" };
        let by_app = community.ask(ada, method, &path, Value::Null).await;
        let method = match by_app.status {
            StatusCode::OK if changes % 2 == 0 => "DELETE",
            StatusCode::OK => "POST",
            _ => method,
        };
        let by_browser = community.send(method, &path, &browser, None).await;
        refused = 0;
        for answer in [by_app, by_browser] {
            if answer.status == StatusCode::OK {
                changes += 1;
            } else {
                answer.is_error(429, "rate_limited");
                refused += 1;
            }
        }
        // One allowance of 60, and one more every two seconds. Two of them would
        // let through twice as many.
        let more = started.elapsed().as_secs() / 2 + 1;
        assert!(changes <= 60 + more, "{changes} changes");
    }
    assert!(changes >= 60, "{changes} changes");
}

#[tokio::test]
async fn too_many_changes_have_to_wait() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    let haul = community
        .post_haul(ada, posted("k", vec![part(false)]))
        .await;
    let path = part_of(&haul, 0, "claim");
    let mut changes = 0;
    let refused = loop {
        let method = if changes % 2 == 0 { "POST" } else { "DELETE" };
        let answer = community.ask(ada, method, &path, Value::Null).await;
        if answer.status != StatusCode::OK {
            break answer;
        }
        changes += 1;
        assert!(changes < 5000, "there is no limit");
    };
    assert!(changes >= 60, "{changes}");
    refused.is_error(429, "rate_limited");
    let wait: u64 = refused.header("retry-after").parse().unwrap();
    assert!((1..=2).contains(&wait), "{wait}");
}

#[tokio::test]
async fn a_rank_saved_by_an_older_app_keeps_what_that_does_not_know() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [owner, officer] = &people[..] else {
        panic!()
    };
    community.give_rank(owner, officer, "officer").await;
    let save = async |mut rank: Value| {
        rank["name"] = json!("Officer");
        let path = "/v1/ranks/officer";
        community.done(owner, "PUT", path, rank).await["permissions"].clone()
    };
    let first = ["invite", "remove_members", "assign_ranks", "view_log"];
    let all = [
        "invite",
        "remove_members",
        "assign_ranks",
        "view_log",
        "manage_hauls",
        "manage_operations",
    ];
    let old = json!({ "permissions": ["invite"] });
    let later = ["manage_hauls", "manage_operations"];
    assert_eq!(save(old).await, json!(["invite", later[0], later[1]]));
    let none = json!({ "permissions": [], "knows": null });
    assert_eq!(save(none).await, json!(later));
    let me = community.done(officer, "GET", "/v1/me", Value::Null).await;
    assert_eq!(me["permissions"], json!(later));
    // Also from an app that knows of more than this server does.
    let newer = [&all[..], &["fly_ships"]].concat();
    let taken = json!({ "permissions": first, "knows": newer });
    assert_eq!(save(taken).await, json!(first));
    let given = json!({ "permissions": ["manage_hauls"], "knows": first });
    assert_eq!(save(given).await, json!([]));
    let given = json!({ "permissions": all, "knows": all });
    assert_eq!(save(given).await, json!(all));
    for knows in [json!("invite"), json!([1])] {
        let body = json!({ "name": "Officer", "permissions": [], "knows": knows });
        let answer = community.ask(owner, "PUT", "/v1/ranks/officer", body);
        answer.await.is_error(400, "bad_request");
    }
}

// At the same moment. Each of these goes on for a few rounds, and whatever comes
// first, all has to fit together in the end.

/// Send all of these at once.
async fn at_once(
    community: &Arc<Community>,
    requests: Vec<(String, &'static str, String, Value)>,
) -> Vec<Answer> {
    let sent: Vec<_> = requests
        .into_iter()
        .map(|(token, method, path, body)| {
            let community = community.clone();
            let body = (!body.is_null()).then_some(body);
            tokio::spawn(async move { community.api(method, &path, &token, body).await })
        })
        .collect();
    let mut answers = Vec::new();
    for answer in sent {
        answers.push(answer.await.unwrap());
    }
    answers
}

/// Members on a clock that goes on as usual.
async fn crowd(count: u32) -> (Arc<Community>, Vec<Person>) {
    let community = Arc::new(Community::new().await);
    let (token, id) = community.owner().await;
    let mut people = vec![Person { token, id }];
    let link = community.new_link(&people[0].token, count).await;
    for number in 1..count {
        let (token, id) = community.sign_in(user(number), Some(&link)).await;
        people.push(Person { token, id });
    }
    (community, people)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_one_of_many_gets_a_part() {
    let (community, people) = crowd(5).await;
    for round in 0..8 {
        let new = posted(&format!("k{round}"), vec![part(false)]);
        let haul = community.post_haul(&people[0], new).await;
        let path = part_of(&haul, 0, "claim");
        // Each of them twice, as if they had pressed twice.
        let twice = people.iter().chain(&people);
        let requests = twice.map(|by| (by.token.clone(), "POST", path.clone(), Value::Null));
        let answers = at_once(&community, requests.collect()).await;
        let (won, lost): (Vec<_>, Vec<_>) = answers
            .iter()
            .partition(|answer| answer.status == StatusCode::OK);
        assert_eq!((won.len(), lost.len()), (2, 8));
        assert_eq!(won[0].json(), won[1].json());
        assert_eq!(won[0].json()["version"], 2);
        for answer in lost {
            answer.is_error(409, "part_taken");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_haul_sent_several_times_at_once_is_posted_once() {
    let (community, people) = crowd(2).await;
    for round in 0..8 {
        let new = posted(&format!("k{round}"), vec![part(true)]);
        // Somebody else may have the same key.
        let by = [0, 0, 0, 0, 1].map(|by: usize| &people[by]);
        let requests = by.map(|by| (by.token.clone(), "POST", "/v1/hauls".into(), new.clone()));
        let answers = at_once(&community, requests.into()).await;
        let made = answers[..4]
            .iter()
            .filter(|answer| answer.status == StatusCode::CREATED);
        assert_eq!(made.count(), 1);
        for answer in &answers[1..4] {
            assert_eq!(answer.json(), answers[0].json());
        }
        assert_eq!(answers[4].status, StatusCode::CREATED);
        assert_ne!(answers[4].json()["id"], answers[0].json()["id"]);
    }
    let board = community.board(&people[0]).await;
    assert_eq!(board["open"].as_array().unwrap().len(), 16);
    assert_eq!(board["revision"], 1 + 16);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_changes_a_haul_after_it_was_closed() {
    let (community, people) = crowd(3).await;
    let [poster, holder, other] = &people[..] else {
        panic!()
    };
    for round in 0..8 {
        let new = posted(&format!("k{round}"), vec![part(false), part(false)]);
        let haul = community.post_haul(poster, new).await;
        let taken = community.claim(holder, &haul, 0).await;
        let claim = &taken["parts"][0]["claim"];
        let requests = [
            (
                holder,
                "PUT",
                part_of(&haul, 0, "progress"),
                progress(claim, &[true], &[false]),
            ),
            (
                poster,
                "PUT",
                of(&haul, "/close"),
                json!({ "outcome": "cancelled" }),
            ),
            (other, "POST", part_of(&haul, 1, "claim"), Value::Null),
            (
                holder,
                "DELETE",
                part_of(&haul, 0, "claim"),
                json!({ "claim": claim }),
            ),
        ];
        let requests = requests.map(|(by, method, path, body)| {
            let token = by.token.clone();
            (token, method, path, body)
        });
        let answers = at_once(&community, requests.into()).await;
        let end = community.see(poster, &haul);
        let end = end.await;
        assert_eq!(end["outcome"], "cancelled");
        // What was refused came too late, and all the rest is in the version.
        let mut changes = 0;
        for (number, answer) in answers.iter().enumerate() {
            if answer.status == StatusCode::OK {
                changes += 1;
                continue;
            }
            // The holder's own two may come the other way round as well.
            let code = answer.json()["error"].as_str().unwrap().to_owned();
            let may_be = code == "haul_closed" || number == 0 && code == "part_taken";
            assert!(may_be, "{number}: {}", answer.text);
        }
        assert_eq!(end["version"], 2 + changes);
        // The close itself is the last of them.
        assert_eq!(answers[1].json()["version"], end["version"]);
        let part = &end["parts"][0];
        assert!(!part["holder"].is_null() || part["pickups"][0]["done"] == false);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_deleted_in_the_middle_of_it_all_holds_nothing() {
    let (community, people) = crowd(6).await;
    let poster = &people[0];
    for (round, gone) in people[1..].iter().enumerate() {
        let parts = vec![part(false); 3];
        let haul = community
            .post_haul(poster, posted(&format!("k{round}"), parts))
            .await;
        let taken = community.claim(gone, &haul, 0).await;
        let report = progress(&taken["parts"][0]["claim"], &[true], &[true]);
        let ends = if round % 2 == 0 {
            (gone, "/v1/me".to_owned())
        } else {
            (poster, format!("/v1/accounts/{}", gone.id))
        };
        let requests = vec![
            (gone, "PUT", part_of(&haul, 0, "progress"), report),
            (gone, "POST", part_of(&haul, 1, "claim"), Value::Null),
            (ends.0, "DELETE", ends.1, Value::Null),
            (gone, "POST", part_of(&haul, 2, "claim"), Value::Null),
            (
                gone,
                "POST",
                "/v1/hauls".into(),
                posted("own", vec![part(true)]),
            ),
        ];
        let requests = requests.into_iter().map(|(by, method, path, body)| {
            let token = by.token.clone();
            (token, method, path, body)
        });
        for answer in at_once(&community, requests.collect()).await {
            if !answer.status.is_success() {
                answer.is_error(401, "signed_out");
            }
        }
        let after = community.see(poster, &haul);
        for part in after.await["parts"].as_array().unwrap() {
            assert_eq!(part["holder"], Value::Null);
            assert_eq!(part["pickups"][0]["done"], false);
        }
        let board = community.board(poster).await;
        assert!(!board.to_string().contains(&gone.id));
        for haul in board["open"].as_array().unwrap() {
            assert_eq!(haul["poster"]["id"], *poster.id);
        }
    }
}

// On the live connection.

/// Read until nothing new has come for a while. Returns the last state.
async fn settled(stream: &mut Stream) -> Value {
    let mut last = stream.state().await;
    while let Ok(state) = tokio::time::timeout(SECOND * 4, stream.state()).await {
        last = state;
    }
    last
}

#[tokio::test]
async fn everybody_is_told_that_hauls_have_changed() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo, cy]);
    let mut stream = community.watch(ada).await;
    let mut other = community.watch(bo).await;
    let first = settled(&mut stream).await;
    let mut expected = first.clone();
    assert_eq!(expected["hauls"], 1);
    settled(&mut other).await;

    // Several changes make one line, which has nothing else that is new.
    let started = Clock::now();
    let haul = community
        .post_haul(cy, posted("k", vec![part(false), part(false)]))
        .await;
    sleep(SECOND).await;
    community.claim(cy, &haul, 0).await;
    community.claim(ada, &haul, 1).await;
    for stream in [&mut stream, &mut other] {
        let state = stream.state().await;
        let waited = started.elapsed();
        assert!(waited < SECOND * 2 + SOON, "{waited:?}");
        expected["hauls"] = json!(4);
        assert_eq!(state, expected);
        // The number is the one in the list, so an app knows what it has.
        assert_eq!(community.revision(bo).await, 4);
    }
    stream.is_quiet(SECOND * 10).await;

    // What changes nothing is told to nobody.
    community.claim(cy, &haul, 0).await;
    let answer = community.try_claim(cy, &haul, 1);
    answer.await.is_error(409, "part_taken");
    community
        .done(cy, "POST", "/v1/hauls", posted("k", vec![part(false)]))
        .await;
    let answer = community.ask(cy, "POST", "/v1/hauls", posted("k", vec![]));
    answer.await.is_error(400, "bad_request");
    stream.is_quiet(SECOND * 10).await;

    // An app that connects later is told at once where things stand.
    let mut late = community.watch(cy).await;
    assert_eq!(late.state().await["hauls"], 4);
    // So is one that connects after a restart, before anything has changed.
    let folder = &community.folder.0;
    let database = Database::open(folder, community.app.now()).unwrap();
    let restarted = Store::new(database);
    assert_eq!(restarted.live().hauls(), 4);
}

#[tokio::test]
async fn busy_hauls_are_told_every_two_seconds_at_most() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let mut stream = community.watch(ada).await;
    let haul = community
        .post_haul(bo, posted("k", vec![part(false)]))
        .await;
    settled(&mut stream).await;
    let reading = tokio::spawn(async move {
        let mut lines = 1;
        while stream.state().await["hauls"] != 2 + 40 {
            lines += 1;
        }
        lines
    });
    let started = Clock::now();
    let path = part_of(&haul, 0, "claim");
    for number in 0..40 {
        let method = if number % 2 == 0 { "POST" } else { "DELETE" };
        community.done(bo, method, &path, Value::Null).await;
        sleep(SECOND / 4).await;
    }
    let lines = reading.await.unwrap();
    let most = started.elapsed().as_secs() / 2 + 1;
    assert!((2..=most).contains(&lines), "{lines} lines");
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn hauls_hold_up_nothing_that_a_party_is_told() {
    let community = Community::new().await;
    let people = community.people(4).await;
    let [ada, bo, cy, di] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di]);
    let _bo = community.connect(bo).await;
    let code = community.new_party(ada).await;
    let mut stream = community.watch(ada).await;
    let haul = community
        .post_haul(cy, posted("k", vec![part(false)]))
        .await;
    settled(&mut stream).await;

    // Somebody joins while a change of a haul waits to be told.
    community.claim(cy, &haul, 0).await;
    sleep(SECOND).await;
    let started = Clock::now();
    assert_eq!(community.join(bo, &code).await.status, StatusCode::OK);
    let state = stream.state().await;
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    assert_eq!(state["party"]["members"].as_array().unwrap().len(), 2);
    // That line had both, so there is no other for the haul.
    assert_eq!(state["hauls"], 3);
    stream.is_quiet(SECOND * 10).await;

    // A new place and a haul make one line, no later than the place alone.
    let there = json!({ "ship": null, "place": ["Lorville"] });
    let started = Clock::now();
    community.share(bo, there).await;
    sleep(SECOND).await;
    let path = part_of(&haul, 0, "claim");
    community.done(cy, "DELETE", &path, Value::Null).await;
    let state = stream.state().await;
    let waited = started.elapsed();
    let expected = SECOND * 2..SECOND * 2 + SOON;
    assert!(expected.contains(&waited), "{waited:?}");
    assert_eq!(
        state["party"]["members"][1]["status"]["place"][0],
        "Lorville"
    );
    assert_eq!(state["hauls"], 4);
    stream.is_quiet(SECOND * 10).await;

    // That somebody shares no longer waits for neither.
    community.claim(cy, &haul, 0).await;
    let started = Clock::now();
    community.share(bo, Value::Null).await;
    let state = stream.state().await;
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    assert_eq!(state["party"]["members"][1]["status"], Value::Null);
    stream.is_quiet(SECOND * 10).await;
}

#[tokio::test]
async fn hauls_tell_nothing_about_who_is_online_or_in_a_party() {
    let community = Community::new().await;
    let people = community.people(4).await;
    let [ada, bo, cy, di] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di]);
    // Bo appears offline and is in a party with Cy, who does too.
    community.appear(bo, false).await;
    community.appear(cy, false).await;
    let _cy = community.connect(cy).await;
    let code = community.new_party(bo).await;
    assert_eq!(community.join(cy, &code).await.status, StatusCode::OK);
    let mut watcher = community.watch(ada).await;
    let haul = community
        .post_haul(di, posted("k", vec![part(false), part(false)]))
        .await;
    let mut expected = settled(&mut watcher).await;
    assert_eq!(expected["online"], json!(sorted(&[ada])));

    // With an open app and without, the lines are the same, as late as each other.
    let path = part_of(&haul, 0, "claim");
    let mut waited = Vec::new();
    for connected in [false, true] {
        let app = if connected {
            Some(community.connect(bo).await)
        } else {
            None
        };
        watcher.is_quiet(GRACE * 2).await;
        for method in ["POST", "DELETE"] {
            let started = Clock::now();
            community.done(bo, method, &path, Value::Null).await;
            let state = watcher.state().await;
            waited.push(started.elapsed());
            expected["hauls"] = json!(expected["hauls"].as_u64().unwrap() + 1);
            assert_eq!(state, expected);
        }
        drop(app);
        watcher.is_quiet(GRACE * 2).await;
    }
    for time in &waited {
        let differs = waited[0].abs_diff(*time);
        assert!(differs < Duration::from_millis(20), "{waited:?}");
    }
    // Nor does the haul say so, or anything about the party.
    community.claim(bo, &haul, 0).await;
    let seen = community.see(ada, &haul).await;
    let holder = json!({ "id": bo.id, "name": "player1" });
    assert_eq!(seen["parts"][0]["holder"], holder);
}
