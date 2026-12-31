//! Private accounts and the live connection together.

use tokio::time::{Instant as Clock, sleep};

use super::{
    super::live::{GRACE, Person, SECOND, Stream, ids, sorted},
    *,
};
use crate::store::back_up_daily;

/// The owner Ada and the members Bo and Cy, all with passwords and an app, and
/// the browsers in which they joined. The clock jumps over every wait.
async fn three() -> (Community, Vec<Person>, Vec<String>) {
    let community = Community::private().await;
    tokio::spawn(community.app.store().live().clone().keep());
    let (mut people, mut browsers) = (Vec::new(), Vec::new());
    let mut link = community.owner_link.clone();
    for name in ["Ada", "Bo-2", "Cy-3"] {
        let web = community.joined(name, &link).await;
        let (token, id) = (community.token_for(name).await, community.id_of(&web).await);
        people.push(Person { token, id });
        browsers.push(web);
        link = community.new_link(&people[0].token, 1).await;
    }
    tokio::time::pause();
    (community, people, browsers)
}

impl Community {
    async fn tab(&self, web: &str) -> Stream {
        let answer = self.stream_with(("cookie", &format!("{WEB}={web}"))).await;
        assert_eq!(answer.status(), StatusCode::OK);
        let mut tab = Stream {
            body: answer.into_body(),
        };
        tab.state().await;
        tab
    }
}

/// Ada watches, and Bo is in her party from here on.
struct Scene {
    community: Community,
    people: Vec<Person>,
    browsers: Vec<String>,
    watcher: Stream,
    app: Stream,
}

async fn scene() -> Scene {
    let (community, people, browsers) = three().await;
    let mut watcher = community.watch(&people[0]).await;
    watcher.state().await;
    let mut app = community.watch(&people[1]).await;
    app.state().await;
    let code = community.new_party(&people[0]).await;
    let joined = community.join(&people[1], &code).await;
    assert_eq!(joined.status, StatusCode::OK);
    let mut state = watcher.state().await;
    while state["party"]["members"]
        .as_array()
        .is_none_or(|it| it.len() != 2)
    {
        state = watcher.state().await;
    }
    assert_eq!(ids(&state["online"]), sorted(&[&people[0], &people[1]]));
    Scene {
        community,
        people,
        browsers,
        watcher,
        app,
    }
}

impl Scene {
    /// Bo's app is cut off at once, and shown as offline once the grace is over.
    async fn goes_offline_but_stays_in_the_party(&mut self, started: Clock) {
        self.app.ends_within(SECOND).await;
        assert!(started.elapsed() < SECOND);
        let state = self.watcher.state().await;
        let waited = started.elapsed();
        assert!((GRACE..GRACE + SECOND).contains(&waited), "{waited:?}");
        assert_eq!(ids(&state["online"]), sorted(&[&self.people[0]]));
        let member = &state["party"]["members"][1];
        assert_eq!(member["id"], *self.people[1].id);
        assert_eq!(member["online"], false);
        let answer = self
            .community
            .api("GET", "/v1/live", &self.people[1].token, None);
        answer.await.is_error(401, "signed_out");
    }
}

#[tokio::test]
async fn a_changed_password_closes_all_streams_but_that_of_the_browser_it_was_changed_in() {
    let mut scene = scene().await;
    let community = &scene.community;
    // Hashing takes real time, in which the clock would run away.
    tokio::time::resume();
    let other = cookie_of(&community.log_in("Bo-2", SECRET).await, WEB).unwrap();
    let mut own_tab = community.tab(&scene.browsers[1]).await;
    let mut other_tab = community.tab(&other).await;
    let body = json!({ "current": SECRET, "new": OTHER });
    let answer = community.post(PAGES[3], &scene.browsers[1], body).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    tokio::time::pause();
    let started = Clock::now();
    other_tab.ends_within(SECOND).await;
    scene.goes_offline_but_stays_in_the_party(started).await;
    // It is still told what happens.
    let state = own_tab.state().await;
    assert_eq!(ids(&state["online"]), sorted(&[&scene.people[0]]));
    own_tab.is_quiet(GRACE).await;

    // With the new password Bo is back in the same place.
    tokio::time::resume();
    let body = json!({ "username": "Bo-2", "password": OTHER, "app": app() });
    let answer = scene.community.post(PAGES[0], "", body).await.json();
    let code = fields(answer["url"].as_str().unwrap())["code"].clone();
    let answer = scene.community.finish(&code, None).await.json();
    tokio::time::pause();
    let token = answer["token"].as_str().unwrap().to_owned();
    let bo = Person {
        token,
        id: scene.people[1].id.clone(),
    };
    let mut back = scene.community.watch(&bo).await;
    let state = back.state().await;
    assert_eq!(state["party"]["members"][1]["online"], true);
}

#[tokio::test]
async fn a_reset_password_closes_all_streams() {
    let mut scene = scene().await;
    let community = &scene.community;
    let mut tab = community.tab(&scene.browsers[1]).await;
    let (ada, bo) = (&scene.people[0], &scene.people[1]);
    // The link alone changes nothing.
    let code = community.reset_code(&ada.token, &bo.id).await;
    tab.is_quiet(SECOND).await;
    tokio::time::resume();
    let answer = community.use_reset(&code, OTHER).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    tokio::time::pause();
    let started = Clock::now();
    tab.ends_within(SECOND).await;
    scene.goes_offline_but_stays_in_the_party(started).await;
}

#[tokio::test]
async fn a_private_account_that_is_removed_or_deleted_leaves_at_once() {
    for removed in [true, false] {
        let mut scene = scene().await;
        let community = &scene.community;
        let (ada, bo) = (&scene.people[0], &scene.people[1]);
        let mut tab = community.tab(&scene.browsers[1]).await;
        let started = Clock::now();
        let answer = if removed {
            let path = format!("/v1/accounts/{}", bo.id);
            community.api("DELETE", &path, &ada.token, None).await
        } else {
            community.api("DELETE", "/v1/me", &bo.token, None).await
        };
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
        tab.ends_within(SECOND).await;
        scene.app.ends_within(SECOND).await;
        let state = scene.watcher.state().await;
        assert!(started.elapsed() < SECOND);
        assert_eq!(ids(&state["online"]), sorted(&[ada]));
        assert_eq!(state["party"]["members"].as_array().unwrap().len(), 1);
        tokio::time::resume();
    }
}

#[tokio::test]
async fn names_that_look_the_same_have_the_same_tags_in_a_party_as_among_the_members() {
    let (community, people, _) = three().await;
    let ada = &people[0];
    let mut stream = community.watch(ada).await;
    let code = community.new_party(ada).await;
    // Somebody comes from Discord with the names of two private accounts, the
    // second one while that is in the party already.
    community.join(&people[1], &code).await;
    tokio::time::resume();
    let mut twins = Vec::new();
    for (id, name) in [("90007", "ADA"), ("90008", "bo-2")] {
        let link = community.new_link(&ada.token, 1).await;
        let twin = json!({ "id": id, "username": "x", "global_name": name });
        let (token, id) = community.sign_in(twin, Some(&link)).await;
        twins.push(Person { token, id });
    }
    tokio::time::pause();
    for twin in &twins {
        assert_eq!(community.join(twin, &code).await.status, StatusCode::OK);
    }
    let mut party = stream.state().await["party"].clone();
    while party["members"].as_array().is_none_or(|it| it.len() != 4) {
        party = stream.state().await["party"].clone();
    }
    let accounts = community.api("GET", "/v1/accounts", &ada.token, None).await;
    let accounts = accounts.json()["accounts"].clone();
    let members = party["members"].as_array().unwrap();
    for member in members {
        let mut accounts = accounts.as_array().unwrap().iter();
        let listed = accounts.find(|it| it["id"] == member["id"]).unwrap();
        assert_eq!(listed["name"], member["name"]);
        let tag = format!(" ({})", &member["id"].as_str().unwrap()[..5]);
        assert!(member["name"].as_str().unwrap().ends_with(&tag), "{member}");
    }
}

#[tokio::test]
async fn backups_know_nothing_of_parties_streams_or_links() {
    let (community, people, browsers) = three().await;
    let [ada, bo, _] = &people[..] else { panic!() };
    let _streams = (community.connect(ada).await, community.connect(bo).await);
    let party = community.new_party(ada).await;
    community.join(bo, &party).await;
    community.appear(bo, false).await;
    let reset = community.reset_code(&ada.token, &bo.id).await;
    let folder = &community.folder.0;
    back_up_daily(folder, community.app.now()).unwrap();
    let mut files = std::fs::read_dir(folder.join("backups")).unwrap();
    let backup = files.next().unwrap().unwrap().path();
    let holds = |file: &std::path::Path, part: &[u8]| {
        let bytes = std::fs::read(file).unwrap_or_default();
        bytes.windows(part.len()).any(|found| found == part)
    };
    let mut secrets = vec![party.as_bytes().to_vec(), reset.as_bytes().to_vec()];
    secrets.push(secrets::hash(&reset).to_vec());
    for key in [&ada.token, &bo.token, &browsers[0], &browsers[1]] {
        secrets.push(key.as_bytes().to_vec());
        secrets.push(secrets::hash(key).to_vec());
    }
    secrets.push(SECRET.as_bytes().to_vec());
    for (number, secret) in secrets.iter().enumerate() {
        assert!(!holds(&backup, secret), "secret {number}");
    }
    // The code of a party isn't in the original either.
    for file in ["community.db", "community.db-wal"] {
        assert!(!holds(&folder.join(file), party.as_bytes()));
    }
    // What is meant to last does.
    let copy = rusqlite::Connection::open(&backup).unwrap();
    let query = "SELECT visible FROM accounts WHERE id = ?1";
    let visible = |id: &str| {
        copy.query_row(query, [id], |row| row.get::<_, bool>(0))
            .unwrap()
    };
    assert!(visible(&ada.id) && !visible(&bo.id));
    let count = "SELECT count(*) FROM passwords";
    assert_eq!(
        copy.query_row(count, [], |row| row.get::<_, u32>(0))
            .unwrap(),
        3
    );
    sleep(SECOND).await;
}

/// Ways for Bo to get a new password, and to be gone after that.
#[tokio::test]
async fn who_is_gone_after_a_new_password_leaves_no_ghost_behind() {
    for (reset, removed) in [(true, true), (false, true), (false, false)] {
        let mut scene = scene().await;
        let community = &scene.community;
        let (ada, bo) = (&scene.people[0], &scene.people[1]);
        // As the leader, whom nobody else could remove from the party.
        let body = json!({ "id": bo.id });
        let lead = community.party(ada, "PUT", "/leader", body).await;
        assert_eq!(lead.json()["leader"], *bo.id);
        tokio::time::resume();
        if reset {
            let code = community.reset_code(&ada.token, &bo.id).await;
            let answer = community.use_reset(&code, OTHER).await;
            assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        } else {
            let body = json!({ "current": SECRET, "new": OTHER });
            let answer = community.post(PAGES[3], &scene.browsers[1], body).await;
            assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
        }
        tokio::time::pause();
        scene.app.ends_within(SECOND).await;
        let answer = if removed {
            let path = format!("/v1/accounts/{}", bo.id);
            community.api("DELETE", &path, &ada.token, None).await
        } else {
            let cookie = format!("{WEB}={}", scene.browsers[1]);
            let headers = [&OWN[..], &[("cookie", &cookie)]].concat();
            community.send("DELETE", "/v1/me", &headers, None).await
        };
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
        let started = Clock::now();
        let mut state = scene.watcher.state().await;
        while state["online"].as_array().unwrap().len() != 1 {
            state = scene.watcher.state().await;
        }
        assert!(started.elapsed() < SECOND, "{:?}", started.elapsed());
        assert_eq!(state["party"]["leader"], *ada.id);
        assert_eq!(state["party"]["members"].as_array().unwrap().len(), 1);
        tokio::time::resume();
    }
}

#[tokio::test]
async fn a_party_whose_only_member_is_gone_after_a_new_password_is_over() {
    let (community, people, _) = three().await;
    let [ada, bo, _] = &people[..] else { panic!() };
    let app = community.connect(bo).await;
    let party = community.new_party(bo).await;
    let code = community.reset_code(&ada.token, &bo.id).await;
    tokio::time::resume();
    let answer = community.use_reset(&code, OTHER).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    tokio::time::pause();
    // No session is left that the live connection knows of.
    let path = format!("/v1/accounts/{}", bo.id);
    let answer = community.api("DELETE", &path, &ada.token, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    let joined = community.join(ada, &party).await;
    joined.is_error(400, "bad_request");
    drop(app);
}

#[tokio::test]
#[cfg_attr(not(feature = "shared-telemetry"), ignore = "sharing is off")]
async fn a_new_password_ends_at_once_what_the_app_has_shared() {
    let mut scene = scene().await;
    let Scene {
        community,
        people,
        browsers,
        watcher,
        ..
    } = &mut scene;
    let status = json!({ "ship": null, "place": ["Lorville"] });
    community.share(&people[1], status.clone()).await;
    let shares = |party: &Value| party["members"][1]["status"] == status;
    watcher.party_until(shares).await;
    let vitals = json!({ "player": { "health": 50 } });
    community.tell_vitals(&people[1], vitals.clone()).await;
    let id = &*people[1].id;
    assert_eq!(watcher.vitals().await, json!({ id: vitals }));
    // Hashing takes real time, in which the clock would run away.
    tokio::time::resume();
    let body = json!({ "current": SECRET, "new": OTHER });
    let answer = community.post(PAGES[3], &browsers[1], body).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    tokio::time::pause();
    let started = Clock::now();
    let (mut party, mut vitals) = (Value::Null, Value::Null);
    while party.is_null() || shares(&party) || vitals.is_null() {
        let mut line = watcher.line().await.unwrap();
        match line["type"].as_str() {
            Some("state") => party = line["party"].take(),
            Some("vitals") => vitals = line["members"].take(),
            _ => {}
        }
        assert!(started.elapsed() < SECOND);
    }
    assert_eq!(vitals, json!({ id: null }));
    // Only that: they still have their place, and the grace to come back.
    assert_eq!(party["members"][1]["status"], Value::Null);
    assert_eq!(party["members"][1]["online"], true);
}
