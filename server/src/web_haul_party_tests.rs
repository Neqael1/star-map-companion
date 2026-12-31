//! The party of a haul: who gets into it, who is told of it, and that nobody
//! else notices anything.

use super::{super::live::Connected, *};

impl Community {
    async fn press(&self, by: &Person, haul: &Value) -> Answer {
        let path = of(haul, "/party");
        self.ask(by, "POST", &path, Value::Null).await
    }

    /// The same, where nothing may go wrong. Returns the party.
    async fn enter(&self, by: &Person, haul: &Value) -> Value {
        let path = of(haul, "/party");
        self.done(by, "POST", &path, Value::Null).await
    }

    async fn haul_of(&self, by: &Person, key: &str, parts: usize) -> Value {
        self.post_haul(by, posted(key, vec![part(false); parts]))
            .await
    }

    async fn all_connected(&self, people: &[&Person]) -> Vec<Connected> {
        let mut connected = Vec::new();
        for person in people {
            connected.push(self.connect(person).await);
        }
        connected
    }

    async fn close_haul(&self, by: &Person, haul: &Value) {
        let body = json!({ "outcome": "cancelled" });
        self.done(by, "PUT", &of(haul, "/close"), body).await;
    }
}

impl Stream {
    /// Read on until the state is as it should be.
    async fn until(&mut self, is_so: impl Fn(&Value) -> bool) -> Value {
        let reading = async {
            loop {
                let state = self.state().await;
                if is_so(&state) {
                    return state;
                }
            }
        };
        timeout(SECOND * 60, reading).await.expect("never told")
    }
}

fn party_of(haul: &Value, members: usize) -> Value {
    json!({ "haul": haul["id"], "members": members })
}

fn members(party: &Value) -> Vec<&str> {
    let members = party["members"].as_array().unwrap().iter();
    members.map(|it| it["id"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn the_poster_and_whoever_has_a_part_meet_in_one_party_as_agreed() {
    let community = Community::new().await;
    let people = community.people(4).await;
    let [ada, bo, cy, di] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di]);
    let _connected = community.all_connected(&[bo, cy]).await;
    let haul = community.haul_of(ada, "k", 2).await;
    community.claim(bo, &haul, 0).await;
    let mut stream = community.watch(ada).await;
    let mut expected = settled(&mut stream).await;
    assert_eq!(expected["haul_parties"], json!([]));

    let started = Clock::now();
    let party = community.enter(bo, &haul).await;
    let member = |person: &Person, name: &str| {
        json!({
            "id": person.id, "name": name, "online": true, "squad": null, "status": null,
        })
    };
    let code = party["code"].as_str().unwrap().to_owned();
    let mut agreed = super::super::live::agreed(json!({
        "code": code, "leader": bo.id, "hauls": [haul["id"]], "squads": [], "cards": true,
        "members": [member(bo, "player1")],
    }));
    assert_eq!(party, agreed);
    // The poster is told that it is there and how many are in it, and no more.
    expected["haul_parties"] = json!([party_of(&haul, 1)]);
    assert_eq!(stream.state().await, expected);
    assert!(started.elapsed() < SOON, "{:?}", started.elapsed());

    agreed["members"] = json!([member(bo, "player1"), member(ada, "player0")]);
    assert_eq!(community.enter(ada, &haul).await, agreed);
    expected["party"] = agreed.clone();
    expected["haul_parties"] = json!([party_of(&haul, 2)]);
    assert_eq!(stream.state().await, expected);
    // Pressed twice: the same answer, and nobody is told anything.
    assert_eq!(community.enter(ada, &haul).await, agreed);
    assert_eq!(community.enter(bo, &haul).await, agreed);
    stream.is_quiet(SECOND * 5).await;

    // Whoever else asks learns nothing, also with the code of another party.
    let refused = community.press(cy, &haul).await;
    refused.is_error(403, "not_allowed");
    assert!(!refused.text.contains(&code));
    let nothing = json!({ "id": "x" });
    community
        .press(cy, &nothing)
        .await
        .is_error(404, "not_found");
    // A part is enough, at once.
    community.claim(cy, &haul, 1).await;
    assert_eq!(members(&community.enter(cy, &haul).await).len(), 3);
    // And whoever has lost it stays, but can't come back.
    let claim = part_of(&haul, 1, "claim");
    community.done(cy, "DELETE", &claim, Value::Null).await;
    let still = stream.until(|state| state["hauls"] == 5).await;
    assert_eq!(members(&still["party"]).len(), 3);
    community.party(cy, "DELETE", "", Value::Null).await;
    let refused = community.press(cy, &haul).await;
    refused.is_error(403, "not_allowed");

    // The party goes on without the haul.
    community.close_haul(ada, &haul).await;
    let state = stream.until(|state| state["hauls"] == 6).await;
    assert_eq!(state["haul_parties"], json!([]));
    agreed["hauls"] = json!([]);
    assert_eq!(state["party"], agreed);
    for by in [ada, bo] {
        let refused = community.press(by, &haul).await;
        refused.is_error(409, "haul_closed");
    }
}

#[tokio::test]
async fn a_browser_is_told_of_a_party_but_gets_into_none() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let haul = community.haul_of(ada, "k", 1).await;
    community.claim(bo, &haul, 0).await;
    let cookie = in_a_browser(&community, 1).await;
    let answer = community.stream_with(("cookie", &cookie)).await;
    let mut tab = Stream {
        body: answer.into_body(),
    };
    tab.state().await;
    community.enter(ada, &haul).await;
    let state = tab.state().await;
    assert_eq!(state["haul_parties"], json!([party_of(&haul, 1)]));
    // The same refusal as everywhere, whatever the haul is.
    let page = from_our_page(&cookie);
    let others = community.send("POST", "/v1/party", &page, None).await;
    others.is_error(403, "not_allowed");
    for path in [of(&haul, "/party"), "/v1/hauls/x/party".into()] {
        let refused = community.send("POST", &path, &page, None).await;
        assert_eq!(
            (refused.status, &refused.text),
            (others.status, &others.text)
        );
    }
    tab.is_quiet(SECOND * 5).await;
}

#[tokio::test]
async fn whoever_is_a_moment_behind_is_asked_again_and_keeps_their_party() {
    let community = Community::new().await;
    let people = community.people(3).await;
    let [ada, bo, cy] = &people[..] else { panic!() };
    let haul = community.haul_of(ada, "k", 1).await;
    community.claim(bo, &haul, 0).await;
    let _connected = community.all_connected(&[ada, bo, cy]).await;
    let code = community.new_party(ada).await;
    let path = of(&haul, "/party");
    let expecting = async |by: &Person, expect: Value| {
        let body = json!({ "expect": expect });
        community.ask(by, "POST", &path, body).await
    };
    let early = expecting(ada, json!("join")).await;
    early.is_error(409, "party_changed");
    let theirs = expecting(bo, json!("start")).await;
    assert_eq!(theirs.status, StatusCode::OK, "{}", theirs.text);

    let mut stream = community.watch(ada).await;
    let before = settled(&mut stream).await;
    let late = expecting(ada, json!("start")).await;
    late.is_error(409, "party_changed");
    assert_eq!(late.text, early.text);
    stream.is_quiet(SECOND * 5).await;
    assert_eq!(before["party"]["code"], *code);
    assert_eq!(before["party"]["leader"], *ada.id);
    // Anything else isn't understood, and does nothing either.
    let wrong = [
        json!("leave"),
        json!(""),
        json!("Join"),
        json!(1),
        json!([]),
    ];
    for wrong in wrong.into_iter().chain([Value::Null]) {
        expecting(ada, wrong).await.is_error(400, "bad_request");
    }
    let large = json!({ "expect": "join", "filler": "x".repeat(100_000) });
    let answer = community.ask(ada, "POST", &path, large).await;
    answer.is_error(400, "bad_request");
    stream.is_quiet(SECOND * 5).await;

    // Who asks and who may comes first.
    let bad = || Some(json!({ "expect": 1 }));
    let answer = community.api("POST", &path, STATE, bad()).await;
    answer.is_error(401, "signed_out");
    let cookie = in_a_browser(&community, 0).await;
    let page = from_our_page(&cookie);
    let answer = community.send("POST", &path, &page, bad()).await;
    answer.is_error(403, "not_allowed");
    expecting(cy, json!("start"))
        .await
        .is_error(403, "not_allowed");

    // Already in it, both are right, and so is leaving it out.
    for expect in ["join", "start"] {
        let answer = expecting(ada, json!(expect)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        assert_eq!(answer.json()["leader"], *bo.id);
    }
    community.party(ada, "DELETE", "", Value::Null).await;
    let more = json!({ "at": 1 });
    let party = community.done(ada, "POST", &path, more).await;
    assert_eq!(members(&party), [&*bo.id, &*ada.id]);
    community.close_haul(ada, &haul).await;
    expecting(bo, json!("start"))
        .await
        .is_error(409, "haul_closed");
}

#[tokio::test]
async fn a_part_shows_the_party_at_once_and_to_nobody_else() {
    let community = Community::new().await;
    let people = community.people(4).await;
    let [ada, bo, cy, di] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di]);
    let haul = community.haul_of(ada, "k", 2).await;
    let _ada = community.connect(ada).await;
    community.enter(ada, &haul).await;
    let mut with_part = community.watch(bo).await;
    let mut without = community.watch(cy).await;
    settled(&mut with_part).await;
    let mut expected = settled(&mut without).await;
    assert_eq!(expected["haul_parties"], json!([]));
    let path = part_of(&haul, 0, "claim");
    for (method, shown) in [("POST", json!([party_of(&haul, 1)])), ("DELETE", json!([]))] {
        let started = Clock::now();
        community.done(bo, method, &path, Value::Null).await;
        let state = with_part.state().await;
        assert!(started.elapsed() < SOON, "{:?}", started.elapsed());
        assert_eq!(state["haul_parties"], shown);
        // Only that some haul has changed, as late as without any party.
        assert_eq!(without.state().await["haul_parties"], json!([]));
        let waited = started.elapsed();
        assert!(
            (SECOND * 2..SECOND * 2 + SOON).contains(&waited),
            "{waited:?}"
        );
        // The line had the number too, so there is no other for it.
        with_part.is_quiet(SECOND * 5).await;
        without.is_quiet(SECOND).await;
    }
    expected["hauls"] = json!(expected["hauls"].as_u64().unwrap() + 2);
    community.claim(bo, &haul, 0).await;
    expected["hauls"] = json!(expected["hauls"].as_u64().unwrap() + 1);
    assert_eq!(without.state().await, expected);
}

#[tokio::test]
async fn nobody_else_notices_the_party_of_a_haul() {
    let community = Community::new().await;
    let people = community.people(6).await;
    let [ada, bo, cy, di, ed, flo] = &people[..] else {
        panic!()
    };
    let _here = community.say_here(&[ada, bo, cy, di, ed, flo]);
    // Bo appears offline and starts it.
    community.appear(bo, false).await;
    let _connected = community.all_connected(&[ada, bo, cy]).await;
    let haul = community.haul_of(ada, "k", 2).await;
    community.claim(bo, &haul, 0).await;
    community.claim(cy, &haul, 1).await;
    // Di is in no party, and Ed is in another.
    let mut outside = vec![community.watch(di).await, community.watch(ed).await];
    community.new_party(ed).await;
    for stream in &mut outside {
        settled(stream).await;
    }
    let read = async || {
        let mut all = Vec::new();
        for path in ["accounts", "ranks", "status", "hauls"] {
            let path = format!("/v1/{path}");
            all.push(community.api("GET", &path, &di.token, None).await.text);
        }
        all.push(community.see(di, &haul).await.to_string());
        all
    };
    let before = read().await;
    let go_through = async || {
        community.enter(bo, &haul).await;
        for person in [ada, cy] {
            community.enter(person, &haul).await;
        }
        let there = json!({ "ship": null, "place": ["Lorville"] });
        community.share(cy, there).await;
        for person in [ada, cy, bo] {
            community.party(person, "DELETE", "", Value::Null).await;
        }
    };
    go_through().await;
    community.enter(bo, &haul).await;
    for stream in &mut outside {
        stream.is_quiet(SECOND * 5).await;
    }
    assert_eq!(read().await, before);

    // The one whom it concerns isn't told who, nor that Bo is there.
    let mut poster = community.watch(ada).await;
    let state = poster.state().await;
    assert_eq!(state["haul_parties"], json!([party_of(&haul, 1)]));
    assert!(state["party"].is_null());
    assert!(!state.to_string().contains(&bo.id));

    // Nor does it change when something else is told, be it soon or later.
    let mut waited = Vec::new();
    for happens in [false, true] {
        if happens {
            go_through().await;
            sleep(Duration::from_millis(100)).await;
            community.enter(bo, &haul).await;
        }
        let started = Clock::now();
        let coming = community.connect(flo).await;
        outside[0].state().await;
        let soon = started.elapsed();
        drop(coming);
        // After the grace.
        outside[0].state().await;

        let claim = part_of(&haul, 1, "claim");
        let started = Clock::now();
        community.done(cy, "DELETE", &claim, Value::Null).await;
        if happens {
            sleep(SECOND).await;
            community.enter(ada, &haul).await;
        }
        outside[0].state().await;
        waited.push([soon, started.elapsed()]);
        outside[0].is_quiet(SECOND * 5).await;
        community.claim(cy, &haul, 1).await;
        settled(&mut outside[0]).await;
        community.party(bo, "DELETE", "", Value::Null).await;
        community.party(ada, "DELETE", "", Value::Null).await;
    }
    for number in 0..2 {
        let differs = waited[0][number].abs_diff(waited[1][number]);
        assert!(differs < Duration::from_millis(20), "{waited:?}");
    }
}

#[tokio::test]
async fn whoever_is_gone_leaves_the_party_of_a_haul_too() {
    let community = Community::new().await;
    let people = community.people(5).await;
    let [ada, bo, cy, di, _] = &people[..] else {
        panic!()
    };
    let _connected = community.all_connected(&[bo, cy, di]).await;
    let haul = community.haul_of(ada, "k", 4).await;
    let own = community.haul_of(di, "own", 1).await;
    community.claim(ada, &own, 0).await;
    for (number, person) in [bo, cy, di].into_iter().enumerate() {
        community.claim(person, &haul, number).await;
    }
    let mut stream = community.watch(ada).await;
    for person in [di, cy, bo] {
        community.enter(person, &haul).await;
    }
    community.enter(di, &own).await;
    let counts = |of_haul: usize, of_own: usize| {
        let mut all = Vec::new();
        for (haul, count) in [(&haul, of_haul), (&own, of_own)] {
            if count > 0 {
                all.push(party_of(haul, count));
            }
        }
        all.sort_by_key(|it| it["haul"].as_str().unwrap().to_owned());
        json!(all)
    };
    stream.until(|it| it["haul_parties"] == counts(3, 3)).await;
    // The poster of the other one is removed, and so that haul is over.
    let remove = format!("/v1/accounts/{}", di.id);
    for (by, path, left) in [
        (ada, &*remove, 2),
        (cy, "/v1/me", 1),
        // The last one signs out, and there is no party any more.
        (bo, "/v1/session", 0),
    ] {
        let started = Clock::now();
        let answer = community.ask(by, "DELETE", path, Value::Null).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{path}");
        stream
            .until(|it| it["haul_parties"] == counts(left, 0))
            .await;
        assert!(started.elapsed() < SOON * 2, "{path}");
    }
    assert_eq!(members(&community.enter(ada, &haul).await), [&*ada.id]);
}

#[tokio::test]
async fn entering_the_party_of_a_haul_writes_nothing_down_and_has_a_limit() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let haul = community.haul_of(ada, "k", 1).await;
    community.claim(bo, &haul, 0).await;
    let _connected = community.all_connected(&[ada, bo]).await;
    let database = rusqlite::Connection::open(community.folder.0.join("community.db")).unwrap();
    // Counts what others have written since this was opened.
    let written = || {
        let version = database.query_row("PRAGMA data_version", [], |row| row.get::<_, u64>(0));
        version.unwrap()
    };
    let before = written();
    community.enter(ada, &haul).await;
    let mut entered = 0;
    let refused = loop {
        let answer = community.press(bo, &haul).await;
        if answer.status != StatusCode::OK {
            break answer;
        }
        entered += 1;
        assert!(entered < 100, "there is no limit");
        community.party(bo, "DELETE", "", Value::Null).await;
    };
    assert!(entered >= 10, "{entered}");
    refused.is_error(429, "rate_limited");
    let wait: u64 = refused.header("retry-after").parse().unwrap();
    assert!((1..=10).contains(&wait), "{wait}");
    assert_eq!(written(), before);
    // It holds up nothing else, and nobody else.
    community.enter(ada, &haul).await;
    community.new_party(bo).await;
    sleep(Duration::from_secs(wait)).await;
    community.enter(bo, &haul).await;
}

#[tokio::test]
async fn whom_a_haul_concerns_is_told_later_if_it_cannot_be_read_now() {
    let community = Community::new().await;
    let people = community.people(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let _here = community.say_here(&[ada, bo]);
    let _ada = community.connect(ada).await;
    let haul = community.haul_of(ada, "k", 1).await;
    community.enter(ada, &haul).await;
    let mut stream = community.watch(bo).await;
    let before = settled(&mut stream).await;
    let other = rusqlite::Connection::open(community.folder.0.join("community.db")).unwrap();
    let change = |query: &str| other.execute_batch(query).unwrap();
    change(&format!(
        "UPDATE haul_parts SET holder = '{}', claim = 'c';
         UPDATE haul_revision SET revision = revision + 1;
         ALTER TABLE haul_parts RENAME TO away;",
        bo.id
    ));
    // Anything that is written makes the server look.
    community.appear(ada, false).await;
    let state = settled(&mut stream).await;
    assert_eq!(state["haul_parties"], json!([]));
    assert_eq!(state["hauls"], before["hauls"]);
    change("ALTER TABLE away RENAME TO haul_parts");
    community.appear(ada, true).await;
    let state = settled(&mut stream).await;
    assert_eq!(state["haul_parties"], json!([party_of(&haul, 1)]));
    assert_eq!(state["hauls"], before["hauls"].as_u64().unwrap() + 1);
}

// At the same moment.

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn all_who_press_at_once_meet_in_one_party() {
    let (community, people) = crowd(5).await;
    let poster = &people[0];
    for round in 0..8 {
        let haul = community.haul_of(poster, &format!("k{round}"), 4).await;
        for (number, person) in people[1..].iter().enumerate() {
            community.claim(person, &haul, number).await;
        }
        let path = of(&haul, "/party");
        let twice = people.iter().chain(&people);
        let requests = twice.map(|by| (by.token.clone(), "POST", path.clone(), Value::Null));
        let answers = at_once(&community, requests.collect()).await;
        let codes: Vec<_> = answers.iter().map(|it| it.json()["code"].clone()).collect();
        assert!(codes.iter().all(|code| *code == codes[0]), "{codes:?}");
        let party = community.enter(poster, &haul).await;
        assert_eq!(members(&party).len(), 5);
        assert_eq!(party["hauls"], json!([haul["id"]]));
        for person in &people {
            community.party(person, "DELETE", "", Value::Null).await;
        }
        community.close_haul(poster, &haul).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_one_of_two_who_start_at_once_does_and_the_other_keeps_theirs() {
    let (community, people) = crowd(2).await;
    for round in 0..8 {
        let haul = community.haul_of(&people[0], &format!("k{round}"), 1).await;
        community.claim(&people[1], &haul, 0).await;
        let mut codes = Vec::new();
        for person in &people {
            codes.push(community.new_party(person).await);
        }
        let start = json!({ "expect": "start" });
        let path = of(&haul, "/party");
        let requests = people.iter();
        let requests = requests.map(|by| (by.token.clone(), "POST", path.clone(), start.clone()));
        let answers = at_once(&community, requests.collect()).await;
        let first = usize::from(answers[0].status != StatusCode::OK);
        assert_eq!(answers[first].status, StatusCode::OK);
        assert_eq!(answers[first].json()["code"], *codes[first]);
        answers[1 - first].is_error(409, "party_changed");
        // Still theirs, and for no haul.
        let by = &people[1 - first];
        let path = format!("/members/{}/squad", by.id);
        let body = json!({ "squad": null });
        let party = community.party(by, "PUT", &path, body).await.json();
        assert_eq!(party["code"], *codes[1 - first]);
        assert_eq!(party["hauls"], json!([]));
        community.close_haul(&people[0], &haul).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_party_is_for_a_haul_that_closes_at_that_moment() {
    let (community, people) = crowd(2).await;
    let [ada, bo] = &people[..] else { panic!() };
    let mut stream = community.watch(ada).await;
    for round in 0..9 {
        let haul = community.haul_of(ada, &format!("k{round}"), 1).await;
        let taken = community.claim(bo, &haul, 0).await;
        // With its last stop, or by hand.
        let last = progress(&taken["parts"][0]["claim"], &[true], &[true]);
        let closing = match round % 2 {
            0 => (bo, "PUT", part_of(&haul, 0, "progress"), last),
            _ => {
                let body = json!({ "outcome": "delivered" });
                (ada, "PUT", of(&haul, "/close"), body)
            }
        };
        let press = |by| (by, "POST", of(&haul, "/party"), Value::Null);
        let requests = [press(ada), closing, press(bo)];
        let requests =
            requests.map(|(by, method, path, body)| (by.token.clone(), method, path, body));
        let answers = at_once(&community, requests.into()).await;
        assert_eq!(answers[1].status, StatusCode::OK, "{}", answers[1].text);
        for answer in [&answers[0], &answers[2]] {
            if answer.status != StatusCode::OK {
                answer.is_error(409, "haul_closed");
            }
        }
        // Whoever came first has a party, which isn't the haul's any more.
        let revision = community.revision(ada).await;
        let state = stream.until(|state| state["hauls"] == revision).await;
        assert_eq!(state["haul_parties"], json!([]));
        for (by, answer) in [(ada, &answers[0]), (bo, &answers[2])] {
            if answer.status == StatusCode::OK {
                let body = json!({ "squad": null });
                let path = format!("/members/{}/squad", by.id);
                let party = community.party(by, "PUT", &path, body).await.json();
                assert_eq!(party["hauls"], json!([]));
                assert_eq!(party["code"], answer.json()["code"]);
            }
            community.party(by, "DELETE", "", Value::Null).await;
        }
    }
}
