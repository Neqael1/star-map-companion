//! Operations as apps and browsers see them, and what the live connection tells
//! of them. The rules have most of their tests at the database.

use tokio::time::{Instant as Clock, sleep};

use super::{
    live::{Person, SECOND},
    *,
};

/// The delay within which changes are told together, and some more.
const SOON: Duration = Duration::from_millis(500);
const HOUR: u64 = 60 * 60 * 1000;

impl Community {
    async fn call(&self, by: &Person, method: &str, path: &str, body: Value) -> Answer {
        let body = (!body.is_null()).then_some(body);
        self.api(method, path, &by.token, body).await
    }

    /// The same, where nothing may go wrong.
    async fn get_done(&self, by: &Person, method: &str, path: &str, body: Value) -> Value {
        let answer = self.call(by, method, path, body).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.text);
        answer.json()
    }

    /// An operation that starts tomorrow.
    fn plan(&self, key: &str, places: Value) -> Value {
        json!({
            "key": key, "title": "Salvage night", "description": "Bring\nsnacks",
            "place": "Everus Harbor", "starts_at": self.app.now() + 24 * HOUR, "minutes": 90,
            "roles": [{ "name": "Gunners", "places": places }],
        })
    }

    async fn create_operation(&self, by: &Person, key: &str, places: Value) -> Value {
        let body = self.plan(key, places);
        let answer = self.call(by, "POST", "/v1/operations", body).await;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
        answer.json()
    }
}

/// An address below that of an operation.
fn of(operation: &Value, rest: &str) -> String {
    format!("/v1/operations/{}{rest}", operation["id"].as_str().unwrap())
}

fn going(operation: &Value) -> Value {
    json!({
        "answer": "going", "role": operation["roles"][0]["id"], "ship": null,
        "starts_at": operation["starts_at"],
    })
}

fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<_> = value.as_object().unwrap().keys().map(|it| &**it).collect();
    keys.sort_unstable();
    keys
}

#[tokio::test]
async fn an_operation_is_planned_and_signed_up_for_as_agreed() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let list = community
        .get_done(bo, "GET", "/v1/operations", Value::Null)
        .await;
    assert_eq!(
        keys(&list),
        ["epoch", "now", "past", "revision", "upcoming"]
    );
    assert_eq!(
        (&list["revision"], &list["upcoming"]),
        (&json!(1), &json!([]))
    );
    let epoch = list["epoch"].clone();
    assert_eq!(epoch.as_str().unwrap().len(), 32);
    assert!(list["now"].as_u64().unwrap().abs_diff(community.app.now()) < 60_000);

    let plan = community.plan("k", json!(1));
    let refused = community.call(bo, "POST", "/v1/operations", plan.clone());
    refused.await.is_error(403, "not_allowed");
    let answer = community.call(ada, "POST", "/v1/operations", plan.clone());
    let answer = answer.await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
    let made = answer.json();
    // The same once more is the same one.
    let again = community
        .get_done(ada, "POST", "/v1/operations", plan.clone())
        .await;
    assert_eq!(again["id"], made["id"]);

    let summary = [
        "cancelled_at",
        "changes",
        "creator",
        "id",
        "maybe",
        "mine",
        "minutes",
        "place",
        "roles",
        "starts_at",
        "title",
        "version",
    ];
    let mut all = [&summary[..], &["description", "epoch", "now", "signups"]].concat();
    all.sort_unstable();
    assert_eq!(keys(&made), all);
    assert_eq!(made["epoch"], epoch);
    assert_eq!(made["creator"], json!({ "id": ada.id, "name": "player0" }));
    assert_eq!(made["description"], "Bring\nsnacks");
    assert_eq!(made["cancelled_at"], Value::Null);
    let role = made["roles"][0]["id"].clone();
    assert_eq!(
        made["roles"],
        json!([{ "id": role, "name": "Gunners", "places": 1, "going": 0 }])
    );

    community
        .get_done(bo, "PUT", &of(&made, "/signup"), going(&made))
        .await;
    let mut second = going(&made);
    second["ship"] = json!("Hammerhead");
    let after = community
        .get_done(cy, "PUT", &of(&made, "/signup"), second)
        .await;
    let mine = json!({
        "answer": "going", "role": role, "ship": "Hammerhead", "reserve": 1,
        "signed_for": made["starts_at"],
    });
    assert_eq!(after["mine"], mine);
    assert_eq!(
        after["signups"],
        json!([
            { "id": bo.id, "name": "player1", "answer": "going", "role": role, "ship": null,
              "reserve": null },
            { "id": cy.id, "name": "player2", "answer": "going", "role": role,
              "ship": "Hammerhead", "reserve": 1 },
        ])
    );
    let list = community
        .get_done(cy, "GET", "/v1/operations", Value::Null)
        .await;
    assert_eq!(keys(&list["upcoming"][0]), summary);
    assert_eq!(list["upcoming"][0]["mine"], mine);
    assert_eq!(list["revision"], 4);
    let one = community
        .get_done(cy, "GET", &of(&made, ""), Value::Null)
        .await;
    assert_eq!(one["signups"], after["signups"]);

    // The creator removes a sign-up, and the next one moves up.
    let path = of(&made, &format!("/signups/{}", bo.id));
    let refused = community.call(cy, "DELETE", &path, Value::Null).await;
    refused.is_error(403, "not_allowed");
    let after = community.get_done(ada, "DELETE", &path, Value::Null).await;
    assert_eq!(after["signups"][0]["reserve"], Value::Null);
    let after = community
        .get_done(cy, "DELETE", &of(&made, "/signup"), Value::Null)
        .await;
    assert_eq!(after["signups"], json!([]));

    let mut edit = plan.clone();
    edit.as_object_mut().unwrap().remove("key");
    edit["version"] = json!(1);
    edit["title"] = json!("Mining night");
    edit["roles"] = json!([{ "id": role, "name": "Miners", "places": null }]);
    let after = community
        .get_done(ada, "PUT", &of(&made, ""), edit.clone())
        .await;
    assert_eq!(
        (&after["version"], &after["title"]),
        (&json!(2), &json!("Mining night"))
    );
    let refused = community.call(ada, "PUT", &of(&made, ""), edit).await;
    refused.is_error(409, "operation_changed");

    let refused = community
        .call(ada, "DELETE", &of(&made, ""), Value::Null)
        .await;
    refused.is_error(409, "operation_open");
    let cancelled = community
        .get_done(ada, "PUT", &of(&made, "/cancel"), Value::Null)
        .await;
    assert!(cancelled["cancelled_at"].is_u64());
    let path = of(&made, "/signup");
    let refused = community.call(bo, "PUT", &path, going(&made)).await;
    refused.is_error(409, "operation_over");

    let refused = community
        .call(bo, "DELETE", &of(&made, ""), Value::Null)
        .await;
    refused.is_error(403, "not_allowed");
    let removed = community
        .call(ada, "DELETE", &of(&made, ""), Value::Null)
        .await;

    assert_eq!(
        (removed.status, &*removed.text),
        (StatusCode::NO_CONTENT, "")
    );
    for method in ["GET", "DELETE"] {
        let answer = community
            .call(ada, method, &of(&made, ""), Value::Null)
            .await;
        answer.is_error(404, "not_found");
    }

    for (method, path) in [
        ("GET", "/v1/operations/nothing"),
        ("PUT", "/v1/operations/nothing/cancel"),
        ("DELETE", "/v1/operations/nothing/signup"),
        ("GET", "/v1/operations/%ff"),
    ] {
        let answer = community.call(ada, method, path, Value::Null).await;
        answer.is_error(404, "not_found");
    }
    for body in [json!({}), json!({ "answer": "sure", "starts_at": 1 })] {
        let answer = community.call(bo, "PUT", &path, body).await;
        answer.is_error(400, "bad_request");
    }
    // Nobody who isn't signed in learns anything.
    for (method, path) in [
        ("GET", "/v1/operations".to_owned()),
        ("GET", of(&made, "")),
        ("DELETE", of(&made, "")),
        ("POST", "/v1/operations".to_owned()),
        ("PUT", of(&made, "/signup")),
        ("DELETE", of(&made, "/signup")),
    ] {
        let answer = community.api(method, &path, "nobody", None).await;
        answer.is_error(401, "signed_out");
    }
}

#[tokio::test]
async fn only_our_own_page_may_change_operations_from_a_browser() {
    let community = Community::new().await;
    let now = community.app.now();
    let (_, _) = community.owner().await;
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
    let ours = [
        ("x-star-map-api", "1"),
        ("cookie", &*cookie),
        ("origin", PUBLIC_URL),
        ("sec-fetch-site", "same-origin"),
    ];
    let mut theirs = ours;
    theirs[2] = ("origin", "https://elsewhere.example.org");
    theirs[3] = ("sec-fetch-site", "cross-site");
    let plan = community.plan("k", Value::Null);
    let send = async |headers: &[(&str, &str)], method: &str, path: &str, body: Value| {
        let body = (!body.is_null()).then_some(body);
        community.send(method, path, headers, body).await
    };
    let refused = send(&theirs, "POST", "/v1/operations", plan.clone()).await;
    assert!(!refused.status.is_success(), "{}", refused.text);
    let made = send(&ours, "POST", "/v1/operations", plan).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
    let made = made.json();
    let path = of(&made, "/signup");
    for (method, path, body) in [
        ("PUT", path.clone(), going(&made)),
        ("PUT", of(&made, "/cancel"), Value::Null),
        ("DELETE", of(&made, ""), Value::Null),
    ] {
        let refused = send(&theirs, method, &path, body.clone()).await;
        assert!(!refused.status.is_success(), "{path}: {}", refused.text);
        let done = send(&ours, method, &path, body).await;
        assert!(done.status.is_success(), "{path}: {}", done.text);
    }
}

#[tokio::test]
async fn a_request_may_be_64_kib() {
    let community = Community::new().await;
    let people = community.people(1).await;
    let ada = &people[0];
    // What the server doesn't keep is left out, however long.
    let mut plan = community.plan("k", Value::Null);
    plan["more"] = json!("a".repeat(60_000));
    let made = community.call(ada, "POST", "/v1/operations", plan.clone());
    assert_eq!(made.await.status, StatusCode::CREATED);
    let mut edit = plan.clone();
    edit["version"] = json!(1);
    edit["key"] = Value::Null;
    plan["more"] = json!("a".repeat(66_000));
    let refused = community.call(ada, "POST", "/v1/operations", plan.clone());
    refused.await.is_error(400, "bad_request");
    let list = community
        .get_done(ada, "GET", "/v1/operations", Value::Null)
        .await;
    let path = of(&list["upcoming"][0], "");
    community.get_done(ada, "PUT", &path, edit.clone()).await;
    edit["more"] = plan["more"].clone();
    let refused = community.call(ada, "PUT", &path, edit).await;
    refused.is_error(400, "bad_request");
}

#[tokio::test]
async fn two_who_take_the_last_place_at_once_get_one() {
    for _ in 0..5 {
        let community = Arc::new(Community::new().await);
        let (token, _) = community.owner().await;
        let link = community.new_link(&token, 2).await;
        let mut others = Vec::new();
        for number in 1..3 {
            others.push(community.sign_in(user(number), Some(&link)).await.0);
        }
        let plan = Some(community.plan("k", json!(1)));
        let made = community.api("POST", "/v1/operations", &token, plan).await;
        let made = made.json();
        let sent: Vec<_> = others
            .iter()
            .map(|token| {
                let (community, token) = (community.clone(), token.clone());
                let (path, body) = (of(&made, "/signup"), going(&made));
                tokio::spawn(async move { community.api("PUT", &path, &token, Some(body)).await })
            })
            .collect();
        let mut reserves = Vec::new();
        for answer in sent {
            let answer = answer.await.unwrap();
            assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
            reserves.push(answer.json()["mine"]["reserve"].as_u64());
        }
        reserves.sort_unstable();
        assert_eq!(reserves, [None, Some(1)]);
    }
}

#[tokio::test]
async fn everybody_is_told_that_operations_have_changed() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo, cy]);
    let mut stream = community.watch(cy).await;
    let mut expected = stream.state().await;
    assert_eq!(
        (&expected["operations"], &expected["hauls"]),
        (&json!(1), &json!(1))
    );
    stream.is_quiet(SECOND * 10).await;

    // Several changes make one line, which has nothing else that is new.
    let started = Clock::now();
    let made = community.create_operation(ada, "k", Value::Null).await;
    sleep(SECOND).await;
    let path = of(&made, "/signup");
    community.get_done(bo, "PUT", &path, going(&made)).await;
    let state = stream.state().await;
    let waited = started.elapsed();
    assert!(
        (SECOND * 2..SECOND * 2 + SOON).contains(&waited),
        "{waited:?}"
    );
    expected["operations"] = json!(3);
    assert_eq!(state, expected);
    stream.is_quiet(SECOND * 10).await;

    // What changes nothing is told to nobody.
    community.get_done(bo, "PUT", &path, going(&made)).await;
    community.get_done(cy, "DELETE", &path, Value::Null).await;
    stream.is_quiet(SECOND * 10).await;

    // Hauls that change while operations wait to be told are told no later than
    // alone, and in the same line.
    community.get_done(bo, "DELETE", &path, Value::Null).await;
    sleep(SECOND).await;
    let started = Clock::now();
    let haul = json!({
        "key": "h", "title": "Quartz", "note": null, "contract": null,
        "parts": [{ "pickups": [], "deliveries": [{
            "place": { "id": "lorville", "name": "Lorville" },
        }] }],
    });
    let posted = community.call(bo, "POST", "/v1/hauls", haul).await;
    assert_eq!(posted.status, StatusCode::CREATED, "{}", posted.text);
    let state = stream.state().await;
    assert!(started.elapsed() < SECOND + SOON, "{:?}", started.elapsed());
    expected["operations"] = json!(4);
    expected["hauls"] = json!(2);
    assert_eq!(state, expected);
    stream.is_quiet(SECOND * 10).await;

    // An app that connects later is told at once where things stand, also after
    // a restart.
    let mut late = community.watch(ada).await;
    assert_eq!(late.state().await["operations"], 4);
    let folder = &community.folder.0;
    let database = Database::open(folder, community.app.now()).unwrap();
    assert_eq!(Store::new(database).live().operations(), 4);
}

#[tokio::test]
async fn operations_hold_up_nothing_that_a_party_is_told() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo, cy]);
    let _bo = community.connect(bo).await;
    let code = community.new_party(ada).await;
    let mut stream = community.watch(ada).await;
    stream.state().await;
    stream.is_quiet(SECOND * 10).await;

    // Somebody joins while a change of an operation waits to be told.
    community.create_operation(ada, "k", Value::Null).await;
    sleep(SECOND).await;
    let started = Clock::now();
    assert_eq!(community.join(bo, &code).await.status, StatusCode::OK);
    let state = stream.state().await;
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
    assert_eq!(state["party"]["members"].as_array().unwrap().len(), 2);
    assert_eq!(state["operations"], 2);
    stream.is_quiet(SECOND * 10).await;
}

#[tokio::test]
async fn whoever_is_deleted_leaves_their_places() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, cy]);
    let made = community.create_operation(ada, "k", json!(1)).await;
    let path = of(&made, "/signup");
    community.get_done(bo, "PUT", &path, going(&made)).await;
    community.get_done(cy, "PUT", &path, going(&made)).await;
    let mut stream = community.watch(cy).await;
    assert_eq!(stream.state().await["operations"], 4);
    let answer = community.call(bo, "DELETE", "/v1/me", Value::Null).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    let after = community
        .get_done(cy, "GET", &of(&made, ""), Value::Null)
        .await;
    assert_eq!(after["mine"]["reserve"], Value::Null);
    assert!(!after.to_string().contains(&bo.id));
    let mut state = stream.state().await;
    while state["operations"] != 5 {
        state = stream.state().await;
    }
}
