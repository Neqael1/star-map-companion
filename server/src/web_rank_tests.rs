//! Ranks, what they allow, and the activity log.

use super::*;

const ALL: [&str; 6] = [
    "invite",
    "remove_members",
    "assign_ranks",
    "view_log",
    "manage_hauls",
    "manage_operations",
];

/// Somebody signed in.
struct Person {
    token: String,
    id: String,
}

impl Community {
    async fn owner_and(&self, members: u32) -> (Person, Vec<Person>) {
        let (token, id) = self.owner().await;
        let owner = Person { token, id };
        let mut people = Vec::new();
        for number in 1..=members {
            people.push(self.joins(number, &owner).await);
        }
        (owner, people)
    }

    async fn joins(&self, number: u32, owner: &Person) -> Person {
        let link = self.new_link(&owner.token, 1).await;
        let (token, id) = self.sign_in(user(number), Some(&link)).await;
        Person { token, id }
    }

    async fn get(&self, path: &str, by: &Person) -> Value {
        let answer = self.api("GET", path, &by.token, None).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.text);
        answer.json()
    }

    async fn give(&self, by: &Person, to: &Person, rank: &str) -> Answer {
        let path = format!("/v1/accounts/{}/rank", to.id);
        let body = Some(json!({ "rank": rank }));
        self.api("PUT", &path, &by.token, body).await
    }

    async fn role(&self, by: &Person, of: &Person, role: &str) -> Answer {
        let path = format!("/v1/accounts/{}/role", of.id);
        let body = Some(json!({ "role": role }));
        self.api("PUT", &path, &by.token, body).await
    }

    async fn remove(&self, by: &Person, who: &Person) -> Answer {
        let path = format!("/v1/accounts/{}", who.id);
        self.api("DELETE", &path, &by.token, None).await
    }

    /// Make a rank above the ones made before. Returns its ID.
    async fn rank(&self, owner: &Person, name: &str, permissions: &[&str]) -> String {
        let body = json!({ "name": name, "permissions": permissions });
        let answer = self
            .api("POST", "/v1/ranks", &owner.token, Some(body))
            .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        let id = answer.json()["id"].as_str().unwrap().to_owned();
        let mut order = self.order(owner).await;
        order.retain(|other| *other != id);
        order.insert(0, id.clone());
        self.put_order(owner, &json!(order)).await.is_done();
        id
    }

    /// The IDs of all ranks but the default.
    async fn order(&self, by: &Person) -> Vec<String> {
        let ranks = self.get("/v1/ranks", by).await;
        let ranks = ranks["ranks"].as_array().unwrap().iter();
        let ranks = ranks.filter(|rank| rank["default"] == false);
        ranks
            .map(|rank| rank["id"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn put_order(&self, by: &Person, order: &Value) -> Answer {
        let body = Some(json!({ "order": order }));
        self.api("PUT", "/v1/ranks", &by.token, body).await
    }

    /// What `by` is told they may do to `other`.
    async fn can(&self, by: &Person, other: &Person) -> Vec<String> {
        let accounts = self.get("/v1/accounts", by).await;
        let accounts = accounts["accounts"].as_array().unwrap();
        let account = accounts.iter().find(|account| account["id"] == *other.id);
        serde_json::from_value(account.unwrap()["can"].clone()).unwrap()
    }

    /// The log as `kind actor subject`, newest first.
    async fn log(&self, by: &Person) -> Vec<String> {
        let log = self.get("/v1/log", by).await;
        let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
        let entries = log["entries"].as_array().unwrap().iter();
        entries
            .map(|entry| {
                ["kind", "actor", "subject"]
                    .map(|key| text(&entry[key]))
                    .join(" ")
            })
            .collect()
    }
}

impl Answer {
    #[track_caller]
    fn is_done(&self) {
        assert_eq!(self.status, StatusCode::NO_CONTENT, "{}", self.text);
        assert!(self.text.is_empty());
    }
}

#[tokio::test]
async fn everybody_sees_the_members_and_ranks_but_not_when_others_were_there() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(3).await;
    community
        .give(&owner, &people[2], "officer")
        .await
        .is_done();

    let me = community.get("/v1/me", &people[0]).await;
    let rank = json!({ "id": "member", "name": "Member" });
    let expected = json!({
        "id": people[0].id, "name": "player1", "role": "member", "rank": rank, "permissions": [],
        "sign_in": "discord",
    });
    assert_eq!(me, expected);
    let me = community.get("/v1/me", &people[2]).await;
    assert_eq!(me["permissions"], json!(ALL));

    for (reader, fields) in [(&people[0], 6), (&people[2], 7), (&owner, 7)] {
        let list = community.get("/v1/accounts", reader).await;
        let list = list["accounts"].as_array().unwrap();
        let names: Vec<_> = list.iter().map(|one| one["name"].as_str()).collect();
        let expected = ["player0", "player3", "player1", "player2"].map(Some);
        assert_eq!(names, expected);
        for account in list {
            assert_eq!(account.as_object().unwrap().len(), fields);
            assert_eq!(account.get("last_seen_at").is_some(), fields == 7);
        }
        assert_eq!(list[0]["rank"], Value::Null);
        assert_eq!(list[1]["rank"]["name"], "Officer");
    }

    let ranks = |assignable: [bool; 2]| {
        json!({ "ranks": [
            { "id": "officer", "name": "Officer", "permissions": ALL, "members": 1,
              "default": false, "assignable": assignable[0] },
            { "id": "member", "name": "Member", "permissions": [], "members": 2,
              "default": true, "assignable": assignable[1] },
        ]})
    };
    let seen = community.get("/v1/ranks", &people[0]).await;
    assert_eq!(seen, ranks([false, false]));
    let seen = community.get("/v1/ranks", &people[2]).await;
    assert_eq!(seen, ranks([false, true]));
    assert_eq!(
        community.get("/v1/ranks", &owner).await,
        ranks([true, true])
    );
}

/// Every pair of people, every act: what `can` says is what happens, and it is
/// what was agreed.
#[tokio::test]
async fn what_is_offered_is_what_works() {
    // From the top: owner, owner, captain, captain, scout, member.
    const LEVELS: [u32; 6] = [9, 9, 2, 2, 1, 0];
    let mut tried = 0;
    for by in 0..6 {
        for act in ["remove", "rank", "make_owner", "step_down"] {
            let community = Community::new().await;
            let (owner, mut people) = community.owner_and(5).await;
            let scout = community.rank(&owner, "Scout", &["invite"]).await;
            let captain = ["remove_members", "assign_ranks"];
            let captain = community.rank(&owner, "Captain", &captain).await;
            community.role(&owner, &people[0], "owner").await.is_done();
            for (number, rank) in [(1, &captain), (2, &captain), (3, &scout)] {
                community
                    .give(&owner, &people[number], rank)
                    .await
                    .is_done();
            }
            people.insert(0, owner);
            // The others last, because the act may end the actor's own rights.
            let others = (0..6).filter(|other| *other != by).chain([by]);
            for other in others {
                let (actor, subject) = (&people[by], &people[other]);
                let own = by == other;
                let expected = match act {
                    "remove" | "rank" => LEVELS[by] >= 2 && LEVELS[by] > LEVELS[other],
                    "make_owner" => LEVELS[by] == 9 && LEVELS[other] < 9,
                    _ => LEVELS[by] == 9 && own,
                };
                let offered = community.can(actor, subject).await;
                let answer = match act {
                    "remove" => community.remove(actor, subject).await,
                    "rank" => community.give(actor, subject, "member").await,
                    "make_owner" => community.role(actor, subject, "owner").await,
                    _ => community.role(actor, subject, "member").await,
                };
                let case = format!("{act} by {by} to {other}");
                assert_eq!(offered.contains(&act.to_owned()), expected, "{case}");
                if expected {
                    answer.is_done();
                } else if act == "make_owner" && LEVELS[by] == 9 {
                    // An owner already, so there is nothing to do.
                    answer.is_done();
                } else {
                    answer.is_error(403, "not_allowed");
                }
                tried += 1;
            }
        }
    }
    assert_eq!(tried, 6 * 6 * 4);
}

#[tokio::test]
async fn nobody_gives_out_their_own_rank_or_a_higher_one() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(3).await;
    let [officer, member, scout] = &people[..] else {
        unreachable!()
    };
    let admiral = community.rank(&owner, "Admiral", &[]).await;
    community.give(&owner, officer, "officer").await.is_done();
    for rank in ["officer", &admiral] {
        let answer = community.give(officer, member, rank).await;
        answer.is_error(403, "not_allowed");
        let answer = community.give(officer, officer, rank).await;
        answer.is_error(403, "not_allowed");
    }
    for unknown in ["", "Officer", "owner", "' OR 1=1 --", "member\0"] {
        let answer = community.give(officer, member, unknown).await;
        answer.is_error(404, "not_found");
    }
    let nobody = Person {
        token: String::new(),
        id: "nobody".into(),
    };
    let answer = community.give(officer, &nobody, "member").await;
    answer.is_error(404, "not_found");
    let answer = community.give(member, &nobody, "member").await;
    answer.is_error(403, "not_allowed");

    // Somebody above them, even without any permission, is out of reach.
    community.give(&owner, scout, &admiral).await.is_done();
    let answer = community.remove(officer, scout).await;
    answer.is_error(403, "not_allowed");
    // Until the owner turns that around.
    let order = json!(["officer", admiral]);
    community.put_order(&owner, &order).await.is_done();
    community.give(officer, member, &admiral).await.is_done();
    community.remove(officer, scout).await.is_done();
}

#[tokio::test]
async fn what_somebody_may_do_ends_with_their_rank() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(3).await;
    let [officer, other, member] = &people[..] else {
        unreachable!()
    };
    community.give(&owner, officer, "officer").await.is_done();
    community.give(&owner, other, "officer").await.is_done();
    assert!(!community.log(officer).await.is_empty());
    community.give(&owner, officer, "member").await.is_done();
    for (method, path) in [
        ("GET", "/v1/log"),
        ("GET", "/v1/blocked"),
        ("GET", "/v1/invites"),
    ] {
        let answer = community.api(method, path, &officer.token, None).await;
        answer.is_error(403, "not_allowed");
    }
    let answer = community.remove(officer, member).await;
    answer.is_error(403, "not_allowed");
    // The two are no equals any more.
    community.remove(other, officer).await.is_done();
    let answer = community.remove(officer, member).await;
    answer.is_error(401, "signed_out");
}

#[tokio::test]
async fn members_with_the_permission_have_invites_of_their_own() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(2).await;
    for person in &people {
        community.give(&owner, person, "officer").await.is_done();
    }
    let link = community.new_link(&people[0].token, 3).await;
    community.new_link(&owner.token, 1).await;

    let own = community.get("/v1/invites", &people[0]).await;
    assert_eq!(own["invites"].as_array().unwrap().len(), 1);
    assert_eq!(own["invites"][0]["link"], link);
    assert_eq!(own["invites"][0]["by"], "player1");
    let none = community.get("/v1/invites", &people[1]).await;
    assert_eq!(none, json!({ "invites": [] }));
    let all = community.get("/v1/invites", &owner).await;
    assert_eq!(all["invites"].as_array().unwrap().len(), 2);

    let path = format!("/v1/invites/{}", own["invites"][0]["id"].as_str().unwrap());
    let answer = community.api("DELETE", &path, &people[1].token, None).await;
    answer.is_error(404, "not_found");
    community.sign_in(user(5), Some(&link)).await;
    assert_eq!(community.log(&owner).await[0], "joined player1 player5");
    let answer = community.api("DELETE", &path, &owner.token, None).await;
    answer.is_done();

    // Only so many, or one member could fill the disk.
    let (id, now) = (people[0].id.clone(), community.app.now());
    let made = community.app.store().run(move |database| {
        for _ in 0..100 {
            database.invite(&id, 1, 1, now)?;
        }
        Ok(())
    });
    made.await.unwrap();
    let body = json!({ "uses": 1, "days": 1 });
    let token = &people[0].token;
    let answer = community.api("POST", "/v1/invites", token, Some(body));
    answer.await.is_error(403, "not_allowed");
}

#[tokio::test]
async fn invites_end_with_the_permission_to_make_them() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(2).await;
    let person = &people[0];
    let kept = community.new_link(&owner.token, 50).await;
    let scout = community.rank(&owner, "Scout", &["invite"]).await;
    let put = async |id: &str, name: &str, permissions: &[&str]| {
        let body = json!({ "name": name, "permissions": permissions });
        let path = format!("/v1/ranks/{id}");
        let answer = community.api("PUT", &path, &owner.token, Some(body)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    };
    for (round, how) in ["new rank", "changed", "deleted", "stepped down", "removed"]
        .into_iter()
        .enumerate()
    {
        if how == "stepped down" {
            community.role(&owner, person, "owner").await.is_done();
        } else {
            let rank = if how == "removed" { "officer" } else { &scout };
            community.give(&owner, person, rank).await.is_done();
        }
        let link = community.new_link(&person.token, 5).await;
        // Changes that leave the permission leave the invites.
        if how == "changed" {
            put(&scout, "Pathfinder", &["invite", "view_log"]).await;
        }
        if how == "new rank" {
            community.give(&owner, person, "officer").await.is_done();
        }
        let newcomer = user(10 + round as u32);
        community.sign_in(newcomer, Some(&link)).await;
        match how {
            "new rank" => community.give(&owner, person, "member").await.is_done(),
            "changed" => {
                put(&scout, "Pathfinder", &["view_log"]).await;
                put(&scout, "Pathfinder", &["invite"]).await;
            }
            "deleted" => {
                let path = format!("/v1/ranks/{scout}");
                let answer = community.api("DELETE", &path, &owner.token, None).await;
                answer.is_done();
                let me = community.get("/v1/me", person).await;
                assert_eq!(me["rank"]["id"], "member");
            }
            "stepped down" => community.role(person, person, "member").await.is_done(),
            _ => community.remove(&owner, person).await.is_done(),
        }
        let code = community.identify(user(30 + round as u32)).await;
        let answer = community.finish(&code, Some(&link)).await;
        answer.is_error(403, "invite_invalid");
    }
    community.sign_in(user(40), Some(&kept)).await;
}

#[tokio::test]
async fn owners_make_owners_and_step_down_but_one_always_stays() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(2).await;
    let (second, member) = (&people[0], &people[1]);
    assert!(community.can(&owner, &owner).await.is_empty());
    let answer = community.role(&owner, &owner, "member").await;
    answer.is_error(403, "not_allowed");
    let nobody = Person {
        token: String::new(),
        id: "nobody".into(),
    };
    let answer = community.role(&owner, &nobody, "owner").await;
    answer.is_error(404, "not_found");

    community.give(&owner, second, "officer").await.is_done();
    for by in [second, member] {
        for (of, role) in [(by, "owner"), (member, "owner"), (&owner, "member")] {
            let answer = community.role(by, of, role).await;
            answer.is_error(403, "not_allowed");
        }
    }
    community.role(&owner, second, "owner").await.is_done();
    let me = community.get("/v1/me", second).await;
    assert_eq!((&me["role"], &me["rank"]), (&json!("owner"), &Value::Null));
    assert_eq!(me["permissions"], json!(ALL));
    for answer in [
        community.role(second, &owner, "member").await,
        community.remove(second, &owner).await,
        community.give(second, &owner, "member").await,
        community.role(second, member, "member").await,
    ] {
        answer.is_error(403, "not_allowed");
    }

    assert_eq!(community.can(second, second).await, ["step_down"]);
    community.role(second, second, "member").await.is_done();
    // The rank from before counts again.
    let me = community.get("/v1/me", second).await;
    assert_eq!(
        (&me["role"], &me["rank"]["id"]),
        (&json!("member"), &json!("officer"))
    );
    let answer = community.role(second, second, "owner").await;
    answer.is_error(403, "not_allowed");
    let answer = community.role(&owner, &owner, "member").await;
    answer.is_error(403, "not_allowed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_owners_cannot_both_step_down_at_once() {
    let community = Arc::new(Community::new().await);
    let (owner, mut people) = community.owner_and(1).await;
    community.role(&owner, &people[0], "owner").await.is_done();
    people.push(owner);
    let racing: Vec<_> = people
        .into_iter()
        .map(|person| {
            let community = community.clone();
            tokio::spawn(async move { community.role(&person, &person, "member").await.status })
        })
        .collect();
    let mut done = 0;
    for racer in racing {
        done += u32::from(racer.await.unwrap() == StatusCode::NO_CONTENT);
    }
    assert_eq!(done, 1);
}

#[tokio::test]
async fn ranks_are_made_changed_ordered_and_deleted() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(1).await;
    let send = async |method: &str, path: &str, body: Value| {
        community.api(method, path, &owner.token, Some(body)).await
    };
    let body =
        json!({ "name": " Red\u{202e}\n Team ", "permissions": ["view_log", "invite", "invite"] });
    let made = send("POST", "/v1/ranks", body).await.json();
    let id = made["id"].as_str().unwrap().to_owned();
    let expected = json!({
        "id": id, "name": "Red Team", "permissions": ["invite", "view_log"], "members": 0,
        "default": false, "assignable": true,
    });
    assert_eq!(made, expected);
    // Just above the default.
    assert_eq!(community.order(&owner).await, ["officer", &id]);

    let path = format!("/v1/ranks/{id}");
    let long = "é".repeat(25);
    for name in [
        "",
        " \n",
        "\u{200b}",
        "\u{200d}",
        &long,
        "officer",
        "OFFI\u{200d}CER",
        "member",
        "Owner",
        "OWNERS",
        " o w n e r ",
        "Own\u{3164}er",
        "owner\u{200d}s",
    ] {
        let body = json!({ "name": name, "permissions": [] });
        for (method, path) in [("POST", "/v1/ranks"), ("PUT", path.as_str())] {
            let answer = send(method, path, body.clone()).await;
            answer.is_error(400, "bad_request");
        }
    }
    for body in [
        json!({ "name": "A", "permissions": ["everything"] }),
        json!({ "name": "A", "permissions": ["Invite"] }),
        json!({ "name": "A", "permissions": "invite" }),
        json!({ "name": "A", "permissions": [null] }),
        json!({ "name": "A" }),
        json!({ "permissions": [] }),
    ] {
        for (method, path) in [("POST", "/v1/ranks"), ("PUT", path.as_str())] {
            let answer = send(method, path, body.clone()).await;
            answer.is_error(400, "bad_request");
        }
    }
    let longest = "é".repeat(24);
    let body = json!({ "name": longest, "permissions": [] });
    let changed = send("PUT", &path, body).await.json();
    assert_eq!(changed["name"], longest);
    // Another way to write its own name is no clash.
    let body = json!({ "name": longest.to_uppercase(), "permissions": [] });
    assert_eq!(send("PUT", &path, body).await.status, StatusCode::OK);
    let body = json!({ "name": "Recruit", "permissions": ["view_log"] });
    let changed = send("PUT", "/v1/ranks/member", body.clone()).await.json();
    assert_eq!(
        (&changed["default"], &changed["members"]),
        (&json!(true), &json!(1))
    );
    assert!(!community.log(&people[0]).await.is_empty());
    let answer = send("PUT", "/v1/ranks/nothing", body).await;
    answer.is_error(404, "not_found");

    for wrong in [
        json!([]),
        json!(["officer"]),
        json!(["officer", "officer"]),
        json!(["officer", id, id]),
        json!(["officer", "nothing"]),
        json!(["officer", id, "member"]),
        json!(["officer", "member"]),
        json!([1, 2]),
        json!("officer"),
    ] {
        let answer = community.put_order(&owner, &wrong).await;
        answer.is_error(400, "bad_request");
    }
    assert_eq!(community.order(&owner).await, ["officer", &id]);
    community
        .put_order(&owner, &json!([id, "officer"]))
        .await
        .is_done();
    assert_eq!(community.order(&owner).await, [&*id, "officer"]);

    let delete = async |path: &str| community.api("DELETE", path, &owner.token, None).await;
    delete("/v1/ranks/member")
        .await
        .is_error(403, "not_allowed");
    delete(&path).await.is_done();
    delete(&path).await.is_error(404, "not_found");
    delete("/v1/ranks/officer").await.is_done();
    community.put_order(&owner, &json!([])).await.is_done();

    for number in 1..20 {
        let body = json!({ "name": format!("Rank {number}"), "permissions": [] });
        assert_eq!(send("POST", "/v1/ranks", body).await.status, StatusCode::OK);
    }
    let body = json!({ "name": "One more", "permissions": [] });
    let answer = send("POST", "/v1/ranks", body).await;
    answer.is_error(400, "bad_request");
}

#[tokio::test]
async fn ambiguous_requests_and_odd_ids_do_nothing() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(1).await;
    let before = community.get("/v1/accounts", &owner).await;
    let account = format!("/v1/accounts/{}", people[0].id);
    for (path, body) in [
        ("rank", r#"{"rank":"member","rank":"officer"}"#),
        ("rank", r#"{"rank":["officer"]}"#),
        ("rank", r#"{"rank":null}"#),
        ("role", r#"{"role":"member","role":"owner"}"#),
        ("role", r#"{"role":"Owner"}"#),
        ("role", r#"{"role":""}"#),
        ("role", r#"{"role":"owner"} {}"#),
    ] {
        let request = Request::put(format!("{account}/{path}"))
            .header("x-forwarded-for", "8.8.8.8")
            .header("x-star-map-api", "1")
            .header("authorization", format!("Bearer {}", owner.token))
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap();
        let router = router(community.app.clone()).layer(Extension(Peer([127, 0, 0, 1].into())));
        let response = router.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    let long = "x".repeat(2000);
    for odd in ["%FF", "%00", "%25", "..%2F", "%27%20OR%201=1", &long] {
        for (method, path, body) in [
            ("DELETE", format!("/v1/accounts/{odd}"), None),
            ("DELETE", format!("/v1/blocked/{odd}"), None),
            ("DELETE", format!("/v1/invites/{odd}"), None),
            ("DELETE", format!("/v1/ranks/{odd}"), None),
            (
                "PUT",
                format!("/v1/accounts/{odd}/rank"),
                Some(json!({ "rank": "officer" })),
            ),
            (
                "PUT",
                format!("/v1/accounts/{odd}/role"),
                Some(json!({ "role": "owner" })),
            ),
        ] {
            let answer = community.api(method, &path, &owner.token, body).await;
            answer.is_error(404, "not_found");
        }
    }
    assert_eq!(community.get("/v1/accounts", &owner).await, before);
}

#[tokio::test]
async fn the_log_tells_what_was_done() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(3).await;
    let (first, second, third) = (&people[0], &people[1], &people[2]);
    assert_eq!(
        community.log(&owner).await,
        [
            "joined player0 player3",
            "invite_made player0 -",
            "joined player0 player2",
            "invite_made player0 -",
            "joined player0 player1",
            "invite_made player0 -",
            "owner_made - player0",
            "joined - player0",
        ]
    );
    let detail = async |number: usize| {
        let log = community.get("/v1/log", &owner).await;
        let entry = log["entries"][number].clone();
        assert_eq!(entry.as_object().unwrap().len(), 6);
        assert!(entry["at"].as_u64().unwrap() <= unix_time());
        entry["detail"].clone()
    };
    assert_eq!(detail(1).await, json!({ "uses": 1, "days": 7 }));
    assert_eq!(detail(0).await, json!({}));

    // Whatever changes nothing leaves no entry.
    let count = community.log(&owner).await.len();
    community.give(&owner, first, "member").await.is_done();
    community.role(&owner, &owner, "owner").await.is_done();
    let body = json!({ "name": "Officer", "permissions": ALL });
    let token = &owner.token;
    let same = community.api("PUT", "/v1/ranks/officer", token, Some(body));
    assert_eq!(same.await.status, StatusCode::OK);
    community
        .put_order(&owner, &json!(["officer"]))
        .await
        .is_done();
    community
        .role(first, first, "owner")
        .await
        .is_error(403, "not_allowed");
    community
        .remove(first, second)
        .await
        .is_error(403, "not_allowed");
    community.sign_in(user(1), None).await;
    assert_eq!(community.log(&owner).await.len(), count);

    community.give(&owner, first, "officer").await.is_done();
    assert_eq!(
        detail(0).await,
        json!({ "from": "Member", "to": "Officer" })
    );
    let body = json!({ "name": "Marshal", "permissions": ALL });
    community
        .api("PUT", "/v1/ranks/officer", token, Some(body))
        .await;
    assert_eq!(
        detail(0).await,
        json!({ "name": "Marshal", "was": "Officer" })
    );
    let body = json!({ "name": "Marshal", "permissions": ["view_log", "remove_members"] });
    community
        .api("PUT", "/v1/ranks/officer", token, Some(body))
        .await;
    assert_eq!(detail(0).await, json!({ "name": "Marshal" }));
    let scout = community.rank(&owner, "Scout", &[]).await;
    community
        .api("DELETE", &format!("/v1/ranks/{scout}"), token, None)
        .await
        .is_done();
    community.role(&owner, second, "owner").await.is_done();
    community.role(second, second, "member").await.is_done();
    community.remove(first, third).await.is_done();
    let log = community.log(first).await;
    let expected = [
        "removed player1 player3",
        "owner_stepped_down player2 player2",
        "owner_made player0 player2",
        "rank_deleted player0 -",
        "ranks_ordered player0 -",
        "rank_made player0 -",
        "rank_changed player0 -",
        "rank_changed player0 -",
        "rank_given player0 player1",
    ];
    assert_eq!(log[..9], expected);

    // Whoever is let back in, or leaves, is wiped from all of it.
    let path = format!("/v1/blocked/{}", third.id);
    community
        .api("DELETE", &path, &first.token, None)
        .await
        .is_done();
    let log = community.log(&owner).await;
    assert_eq!(log[..2], ["let_back_in player1 -", "removed player1 -"]);
    community
        .api("DELETE", "/v1/me", &first.token, None)
        .await
        .is_done();
    let log = community.log(&owner).await;
    assert_eq!(log[..3], ["left - -", "let_back_in - -", "removed - -"]);
    assert!(
        !log.iter()
            .any(|line| line.contains("player1") || line.contains("player3"))
    );
}

#[tokio::test]
async fn a_player_brought_back_by_the_server_itself_is_wiped_too() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(1).await;
    community.remove(&owner, &people[0]).await.is_done();
    let now = community.app.now();
    let invite = community
        .app
        .store()
        .run(move |database| database.owner_invite(now))
        .await
        .unwrap();
    community.sign_in(user(1), Some(&invite.code)).await;
    let log = community.log(&owner).await;
    let expected = [
        "owner_made - player1",
        "joined - player1",
        "removed player0 -",
    ];
    assert_eq!(log[..3], expected);
}

#[tokio::test]
async fn whoever_did_too_much_is_told_when_to_go_on() {
    let community = Community::new().await;
    let (owner, people) = community.owner_and(1).await;
    community
        .give(&owner, &people[0], "officer")
        .await
        .is_done();
    let link = community.new_link(&people[0].token, 5).await;
    let (id, now) = (people[0].id.clone(), community.app.now());
    let filled = community.app.store().run(move |database| {
        for _ in 0..150 {
            let invite = database.invite(&id, 1, 1, now)?;
            database.delete_invite(&id, &invite.id, now)?;
        }
        Ok(())
    });
    assert!(matches!(filled.await, Err(Problem::RateLimited(_))));
    let body = Some(json!({ "uses": 1, "days": 1 }));
    let token = &people[0].token;
    let answer = community.api("POST", "/v1/invites", token, body).await;
    answer.is_error(429, "rate_limited");
    assert_eq!(answer.header("retry-after"), "3600");

    community.sign_in(user(2), Some(&link)).await;
    assert_eq!(community.log(&people[0]).await[0], "joined player1 player2");
    community.new_link(&owner.token, 1).await;
    let answer = community.api("DELETE", "/v1/me", token, None).await;
    answer.is_done();
}

#[tokio::test]
async fn the_log_is_read_in_pages() {
    let community = Community::new().await;
    let (owner, _) = community.owner_and(0).await;
    let (id, now) = (owner.id.clone(), community.app.now());
    let filled = community.app.store().run(move |database| {
        for _ in 0..59 {
            let invite = database.invite(&id, 1, 1, now)?;
            database.delete_invite(&id, &invite.id, now)?;
        }
        Ok(())
    });
    filled.await.unwrap();
    let mut path = "/v1/log".to_owned();
    let mut ids = Vec::new();
    for (count, more) in [(50, true), (50, true), (20, false)] {
        let page = community.get(&path, &owner).await;
        let entries = page["entries"].as_array().unwrap();
        assert_eq!((entries.len(), &page["more"]), (count, &json!(more)));
        ids.extend(entries.iter().map(|entry| entry["id"].as_i64().unwrap()));
        path = format!("/v1/log?before={}", ids.last().unwrap());
    }
    assert!(ids.is_sorted_by(|a, b| a > b));
    for before in ["-1", "0"] {
        let page = community
            .get(&format!("/v1/log?before={before}"), &owner)
            .await;
        assert_eq!(page, json!({ "entries": [], "more": false }));
    }
    for wrong in ["", "x", "1.5", "99999999999999999999", "1&before=2"] {
        let path = format!("/v1/log?before={wrong}");
        let answer = community.api("GET", &path, &owner.token, None).await;
        answer.is_error(400, "bad_request");
    }
}
