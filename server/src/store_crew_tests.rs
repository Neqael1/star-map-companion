//! Crews and free parts in the database: the update that brings them, what ends
//! with a claim or an account, and what listing free parts costs.

use super::*;

fn code<T>(result: Result<T, Problem>) -> &'static str {
    result.err().map_or("ok", |problem| problem.describe().1)
}

fn claim_of(database: &mut Database, by: &str, haul: &str, part: usize) -> String {
    let seen = seen(database, by, haul);
    seen["parts"][part]["claim"].as_str().unwrap().to_owned()
}

/// Claim a part and offer so many seats. Returns the claim.
fn hold(database: &mut Database, by: &str, haul: &Haul, part: usize, seats: u32) -> String {
    let id = &haul.parts[part].id;
    database.claim_part(by, &haul.id, id, NOW).unwrap();
    let claim = claim_of(database, by, &haul.id, part);
    let offered = database.set_seats(by, &haul.id, id, &claim, seats, NOW);
    offered.unwrap();
    claim
}

fn take(database: &mut Database, by: &str, haul: &Haul, part: usize, holder: &str) -> &'static str {
    let id = &haul.parts[part].id;
    code(database.join_crew(by, &haul.id, id, "loading", holder, NOW))
}

/// The names of who is in the crew of a part, as `by` sees it.
fn crew(database: &mut Database, by: &str, haul: &Haul, part: usize) -> Vec<String> {
    let seen = seen(database, by, &haul.id);
    let crew = seen["parts"][part]["crew"].as_array().unwrap().iter();
    crew.map(|it| it["id"].as_str().unwrap().to_owned())
        .collect()
}

fn summary(database: &mut Database, by: &str, list: &str, haul: &Haul) -> [u64; 2] {
    let board = board(database, by);
    let mut hauls = board[list].as_array().unwrap().iter();
    let found = hauls.find(|it| it["id"] == haul.id.as_str()).unwrap();
    ["seats", "crewed"].map(|count| found[count].as_u64().unwrap())
}

fn rows(database: &Database) -> u32 {
    column(database, "SELECT count(*) FROM haul_crew")[0]
}

#[test]
fn a_database_from_0_10_0_gets_crews_and_keeps_its_hauls() {
    let folder = Folder::new();
    let mut old = open_version(&folder, 6);
    let [owner, bo] = [0, 1].map(|number| join(&mut old, number).1.id);
    let stops = kept_stops();
    old.connection
        .execute_batch(&format!(
            "INSERT INTO hauls (number, id, version, poster, posted_at, closed_at, outcome, title,
                 scu, origins, destinations) VALUES
                 (1, 'open', 3, '{owner}', {NOW}, NULL, NULL, 'Open', 16, '[]', '[]'),
                 (2, 'done', 4, '{owner}', {NOW}, {NOW}, 'delivered', 'Done', 16, '[]', '[]');
             INSERT INTO haul_parts (id, haul, position, holder, claim, pickups_done,
                 deliveries_done, stops) VALUES
                 ('a', 1, 0, '{bo}', 'claim-a', '1', '0', '{stops}'),
                 ('b', 1, 1, NULL, NULL, '0', '0', '{stops}'),
                 ('c', 2, 0, '{bo}', 'claim-c', '1', '1', '{stops}');
             UPDATE haul_revision SET revision = 9;"
        ))
        .unwrap();
    drop(old);

    let mut database = open(&folder);
    let made = backups(&folder);
    assert_eq!(made, ["community-2026-12-27-120000-before-v8.db"]);
    assert_eq!(revision(&database), 9);
    let open_now = seen(&mut database, &bo, "open");
    assert_eq!(open_now["version"], 3);
    let parts = &open_now["parts"];
    assert_eq!(parts[0]["holder"]["id"], bo.as_str());
    assert_eq!(parts[0]["claim"], "claim-a");
    assert_eq!(parts[0]["pickups"][0]["done"], true);
    for part in parts.as_array().unwrap() {
        assert_eq!((&part["seats"], &part["crew"]), (&json!(0), &json!([])));
    }
    assert_eq!(
        seen(&mut database, &bo, "done")["parts"][0]["claim"],
        "claim-c"
    );
    let listed = board(&mut database, &owner);
    for list in ["open", "closed"] {
        assert_eq!(
            (&listed[list][0]["seats"], &listed[list][0]["crewed"]),
            (&json!(0), &json!(0))
        );
    }
    let free = serde_json::to_value(database.free_parts(&owner).unwrap()).unwrap();
    assert_eq!(free["parts"].as_array().unwrap().len(), 1);
    assert_eq!(free["parts"][0]["part"]["id"], "b");
    let offered = database.set_seats(&bo, "open", "a", "claim-a", 1, NOW);
    assert_eq!(code(offered), "ok");
    let joined = database.join_crew(&owner, "open", "a", "escort", &bo, NOW);
    assert_eq!(code(joined), "ok");
    let closed = database.join_crew(&owner, "done", "c", "escort", &bo, NOW);
    assert_eq!(code(closed), "haul_closed");

    // The backup from before can be put back, and is updated again.
    drop(database);
    restore(&folder.0, &made[0], NOW + SECOND).unwrap();
    let mut database = open(&folder);
    assert_eq!(version(&database.connection).unwrap(), MIGRATIONS.len());
    assert_eq!(rows(&database), 0);
    assert_eq!(seen(&mut database, &bo, "open")["parts"][0]["seats"], 0);
}

/// The stops of a part as they are kept.
fn kept_stops() -> String {
    let stop = |place: &str| {
        let mut stop = stop(place, json!(8));
        stop.as_object_mut().unwrap().remove("done");
        stop
    };
    json!({ "pickups": [stop("area18")], "deliveries": [stop("lorville")] }).to_string()
}

#[test]
fn what_is_about_a_claim_ends_with_it() {
    for how in ["given back", "freed", "deleted", "removed"] {
        let folder = Folder::new();
        let mut database = open(&folder);
        let [owner, holder, mate, gone] =
            [0, 1, 2, 3].map(|number| join(&mut database, number).1.id);
        let haul = post(&mut database, &owner, "k", 2, NOW);
        let claim = hold(&mut database, &holder, &haul, 0, 3);
        hold(&mut database, &mate, &haul, 1, 2);
        for account in [&mate, &gone] {
            assert_eq!(take(&mut database, account, &haul, 0, &holder), "ok");
        }
        let part = &haul.parts[0].id;
        let removed = database.leave_crew(&holder, &haul.id, part, &gone, None, NOW);
        removed.unwrap();
        assert_eq!(take(&mut database, &gone, &haul, 0, &holder), "not_allowed");
        let before = revision(&database);
        let version = seen(&mut database, &owner, &haul.id)["version"].clone();
        match how {
            "given back" => {
                let given = database.free_part(&holder, &haul.id, part, Some(&claim), None, NOW);
                given.unwrap();
            }
            "freed" => {
                let freed = database.free_part(&owner, &haul.id, part, None, None, NOW);
                freed.unwrap();
            }
            "deleted" => database.delete_own_account(&holder, NOW).unwrap(),
            _ => {
                database.remove_account(&owner, &holder, NOW).unwrap();
            }
        }
        assert_eq!(revision(&database), before + 1, "{how}");
        let now = seen(&mut database, &owner, &haul.id);
        assert_eq!(now["version"], version.as_u64().unwrap() + 1, "{how}");
        assert_eq!(now["parts"][0]["seats"], 0, "{how}");
        assert_eq!(now["parts"][0]["crew"], json!([]), "{how}");
        // The other claim of this haul goes on, and nothing of the ended one is left.
        assert_eq!(now["parts"][1]["seats"], 2, "{how}");
        assert_eq!(rows(&database), 0, "{how}");

        // Whoever was removed may join the next one.
        hold(&mut database, &owner, &haul, 0, 1);
        assert_eq!(take(&mut database, &gone, &haul, 0, &owner), "ok", "{how}");
    }
}

#[test]
fn whoever_is_gone_leaves_their_seat_open_and_no_trace() {
    for removed in [false, true] {
        let folder = Folder::new();
        let mut database = open(&folder);
        let [owner, gone, other] = [0, 1, 2].map(|number| join(&mut database, number).1.id);
        // A seat in an open haul, in a closed one, and having been removed from one.
        let open_one = post(&mut database, &owner, "a", 1, NOW);
        hold(&mut database, &owner, &open_one, 0, 1);
        let closed = post(&mut database, &owner, "b", 1, NOW);
        hold(&mut database, &owner, &closed, 0, 2);
        let banned = post(&mut database, &owner, "c", 1, NOW);
        hold(&mut database, &owner, &banned, 0, 1);
        for haul in [&open_one, &closed, &banned] {
            assert_eq!(take(&mut database, &gone, haul, 0, &owner), "ok");
        }
        assert_eq!(take(&mut database, &other, &closed, 0, &owner), "ok");
        let part = &banned.parts[0].id;
        let put_out = database.leave_crew(&owner, &banned.id, part, &gone, None, NOW);
        put_out.unwrap();
        let close = database.close_haul(&owner, &closed.id, Outcome::Cancelled, NOW);
        close.unwrap();
        let versions = |database: &mut Database| {
            [&open_one, &closed, &banned].map(|haul| {
                let seen = seen(database, &owner, &haul.id);
                seen["version"].as_u64().unwrap()
            })
        };
        let [first, second, third] = versions(&mut database);
        let before = revision(&database);

        if removed {
            database.remove_account(&owner, &gone, NOW).unwrap();
        } else {
            database.delete_own_account(&gone, NOW).unwrap();
        }
        let mut found = mentions(&database, &gone);
        found.retain(|place| !(removed && place.starts_with("activity.")));
        let expected = if removed { vec!["blocked.id"] } else { vec![] };
        assert_eq!(found, expected);
        assert_eq!(revision(&database), before + 1);
        // Where they were only remembered as removed, nothing to see has changed.
        assert_eq!(versions(&mut database), [first + 1, second + 1, third]);
        // Nobody can take a seat in a closed one, so none is open there.
        assert_eq!(summary(&mut database, &owner, "closed", &closed), [0, 0]);
        assert_eq!(crew(&mut database, &owner, &open_one, 0), [""; 0]);
        assert_eq!(
            crew(&mut database, &owner, &closed, 0),
            std::slice::from_ref(&other)
        );
        assert_eq!(summary(&mut database, &owner, "open", &open_one), [1, 0]);
        assert_eq!(take(&mut database, &other, &open_one, 0, &owner), "ok");
    }
}

#[test]
fn a_delivered_haul_keeps_its_crew_until_it_is_deleted() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, mate] = [0, 1].map(|number| join(&mut database, number).1.id);
    let haul = post(&mut database, &owner, "k", 1, NOW);
    let claim = hold(&mut database, &owner, &haul, 0, 3);
    assert_eq!(take(&mut database, &mate, &haul, 0, &owner), "ok");
    assert_eq!(summary(&mut database, &mate, "open", &haul), [2, 1]);
    assert_eq!(summary(&mut database, &owner, "open", &haul), [2, 0]);
    // The crew delivers the last stop, which closes the haul.
    let done = progress(&claim, true, true);
    let sent = database.set_progress(&mate, &haul.id, &haul.parts[0].id, &done, NOW);
    assert!(sent.unwrap().closed_at.is_some());
    assert_eq!(
        crew(&mut database, &mate, &haul, 0),
        std::slice::from_ref(&mate)
    );
    assert_eq!(claim_of(&mut database, &mate, &haul.id, 0), claim);
    assert_eq!(summary(&mut database, &mate, "closed", &haul), [0, 1]);
    database.tidy(NOW + 30 * DAY - 1).unwrap();
    assert_eq!(rows(&database), 1);
    database.tidy(NOW + 30 * DAY).unwrap();
    assert_eq!(rows(&database), 0);
}

#[test]
fn a_crew_belongs_to_the_haul_while_it_is_in_it() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, holder, mate, other] = [0, 1, 2, 3].map(|number| join(&mut database, number).1.id);
    let haul = post(&mut database, &owner, "k", 1, NOW);
    hold(&mut database, &holder, &haul, 0, 1);
    let concerned = |database: &Database, ids: &[&String]| {
        let expected: HashSet<_> = ids.iter().map(|id| id.to_string()).collect();
        let asked = database.concerned_by_open_haul(&haul.id).unwrap();
        assert_eq!(asked, Some(expected));
    };
    concerned(&database, &[&owner, &holder]);
    assert_eq!(take(&mut database, &mate, &haul, 0, &holder), "ok");
    concerned(&database, &[&owner, &holder, &mate]);
    assert!(database.concerned_by_haul(&haul.id, &mate).is_ok());
    assert_eq!(
        code(database.concerned_by_haul(&haul.id, &other)),
        "not_allowed"
    );
    let part = &haul.parts[0].id;
    let put_out = database.leave_crew(&holder, &haul.id, part, &mate, None, NOW);
    put_out.unwrap();
    concerned(&database, &[&owner, &holder]);
    assert_eq!(
        code(database.concerned_by_haul(&haul.id, &mate)),
        "not_allowed"
    );
}

#[test]
fn only_what_changes_a_crew_counts_towards_the_allowance() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, mate] = [0, 1].map(|number| join(&mut database, number).1.id);
    let haul = post(&mut database, &owner, "k", 1, NOW);
    let claim = hold(&mut database, &owner, &haul, 0, 1);
    let part = &haul.parts[0].id;
    let role = |database: &mut Database, role| {
        code(database.join_crew(&mate, &haul.id, part, role, &owner, NOW))
    };
    for number in 0..60 {
        let next = if number % 2 == 0 { "loading" } else { "escort" };
        assert_eq!(role(&mut database, next), "ok", "{number}");
        // Pressed twice.
        assert_eq!(role(&mut database, next), "ok");
    }
    assert_eq!(role(&mut database, "flying"), "rate_limited");
    assert_eq!(role(&mut database, "escort"), "ok");
    let leave = database.leave_crew(&mate, &haul.id, part, &mate, None, NOW);
    assert_eq!(code(leave), "rate_limited");
    for seats in 2..=7 {
        let offered = database.set_seats(&owner, &haul.id, part, &claim, seats, NOW);
        if offered.is_err() {
            assert_eq!(code(offered), "rate_limited");
            return;
        }
    }
}

#[test]
fn whom_the_holder_removes_cannot_come_back_even_if_they_have_just_left() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, left, never, gone] = [0, 1, 2, 3].map(|number| join(&mut database, number).1.id);
    let haul = post(&mut database, &owner, "k", 1, NOW);
    let claim = hold(&mut database, &owner, &haul, 0, 3);
    let part = &haul.parts[0].id;
    let remove = |database: &mut Database, account: &str, claim: Option<&str>| {
        code(database.leave_crew(&owner, &haul.id, part, account, claim, NOW))
    };
    assert_eq!(take(&mut database, &left, &haul, 0, &owner), "ok");
    let leaving = database.leave_crew(&left, &haul.id, part, &left, Some(&claim), NOW);
    leaving.unwrap();
    // Without the claim it says nothing about what the holder was asked.
    assert_eq!(remove(&mut database, &left, None), "ok");
    assert_eq!(rows(&database), 0);
    let before = (revision(&database), seen(&mut database, &owner, &haul.id));
    for account in [&left, &never, &owner] {
        assert_eq!(remove(&mut database, account, Some(&claim)), "ok");
    }
    assert_eq!(remove(&mut database, "nobody", Some(&claim)), "ok");
    // Nothing that anybody can see.
    let after = (revision(&database), seen(&mut database, &owner, &haul.id));
    assert_eq!(after, before);
    assert_eq!(rows(&database), 2);
    for account in [&left, &never] {
        assert_eq!(
            take(&mut database, account, &haul, 0, &owner),
            "not_allowed"
        );
    }
    // Leaving bars nobody, also when done twice.
    let twice = database.leave_crew(&gone, &haul.id, part, &gone, Some(&claim), NOW);
    twice.unwrap();
    assert_eq!(take(&mut database, &gone, &haul, 0, &owner), "ok");
    // It ends with the claim like the rest.
    let given = database.free_part(&owner, &haul.id, part, None, None, NOW);
    given.unwrap();
    assert_eq!(rows(&database), 0);
}

#[test]
fn one_poster_does_not_crowd_the_others_out_of_the_free_parts() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [small, large] = [0, 1].map(|number| join(&mut database, number).1.id);
    let first = post(&mut database, &small, "first", 3, NOW);
    for number in 0..10 {
        post(
            &mut database,
            &large,
            &format!("k{number}"),
            30,
            NOW + MINUTE,
        );
    }
    let found = free(&mut database, &small);
    let theirs = found
        .iter()
        .filter(|it| it["poster"]["id"] == large.as_str());
    assert_eq!((theirs.count(), found.len()), (100, 103));
    assert_eq!(found[100]["haul"], first.id.as_str());
}

/// As many open hauls as there can be, each with 50 parts, all of them taken.
/// Ten accounts have posted them in turn.
fn fill_board(database: &mut Database) -> String {
    let posters: Vec<_> = (0..10).map(|number| join(database, number).1.id).collect();
    for (number, poster) in posters.iter().enumerate() {
        database
            .connection
            .execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS posters (number INTEGER PRIMARY KEY, id TEXT);
                 INSERT INTO posters VALUES ({number}, '{poster}');"
            ))
            .unwrap();
    }
    let owner = posters[0].clone();
    let stops = kept_stops();
    database
        .connection
        .execute_batch(&format!(
            "WITH RECURSIVE n (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM n LIMIT 200)
             INSERT INTO hauls (number, id, poster, posted_at, title, origins, destinations)
             SELECT n, 'h' || n, (SELECT id FROM posters WHERE posters.number = n % 10), {NOW} + n,
                 'Haul ' || n, '[]', '[]' FROM n;
             WITH RECURSIVE p (p) AS (SELECT 0 UNION ALL SELECT p + 1 FROM p LIMIT 50)
             INSERT INTO haul_parts (id, haul, position, holder, claim, pickups_done,
                 deliveries_done, stops)
             SELECT number || '-' || p, number, p, '{owner}', 'c', '0', '0', '{stops}'
             FROM hauls, p;"
        ))
        .unwrap();
    owner
}

fn free(database: &mut Database, by: &str) -> Vec<Value> {
    let free = serde_json::to_value(database.free_parts(by).unwrap()).unwrap();
    free["parts"].as_array().unwrap().clone()
}

/// What the last listing cost SQLite.
fn cost(database: &mut Database) -> i32 {
    let steps = std::mem::take(&mut database.free_steps);
    // No reading of a whole table, and nothing to sort afterwards.
    assert_eq!((steps.scanned, steps.sorts), (0, 0));
    steps.work
}

#[test]
fn free_parts_cost_no_more_however_many_parts_are_taken() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let owner = fill_board(&mut database);
    let parts: Vec<u32> = column(&database, "SELECT count(*) FROM haul_parts");
    assert_eq!(parts, [10_000]);

    assert_eq!(free(&mut database, &owner).len(), 0);
    let none = cost(&mut database);
    // A few looks for each haul. Reading the parts would take many for each of them.
    assert!(none < 200 * 30, "{none}");

    // One that has been delivered and one without a holder are told apart.
    database
        .connection
        .execute_batch(
            "UPDATE haul_parts SET holder = NULL WHERE id IN ('3-0', '3-49', '200-7', '1-1');
             UPDATE haul_parts SET holder = NULL, pickups_done = '1', deliveries_done = '1'
             WHERE id = '100-5';",
        )
        .unwrap();
    let found = free(&mut database, &owner);
    let shown: Vec<_> = found
        .iter()
        .map(|it| {
            (
                it["haul"].as_str().unwrap().to_owned(),
                it["number"].as_u64().unwrap(),
                it["of"].as_u64().unwrap(),
            )
        })
        .collect();
    let expected = [("h200", 8), ("h3", 1), ("h3", 50), ("h1", 2)];
    assert_eq!(
        shown,
        expected.map(|(haul, number)| (haul.to_owned(), number, 50))
    );
    let some = cost(&mut database);
    assert!(some < none + 2_000, "{none} {some}");

    // A closed haul is not among them.
    database
        .connection
        .execute(
            "UPDATE hauls SET closed_at = 1, outcome = 'cancelled' WHERE number = 3",
            [],
        )
        .unwrap();
    assert_eq!(free(&mut database, &owner).len(), 2);
    cost(&mut database);

    // Only so many at once, and from the newest.
    database
        .connection
        .execute("UPDATE haul_parts SET holder = NULL", [])
        .unwrap();
    let found = free(&mut database, &owner);
    assert_eq!(found.len(), 500);
    assert_eq!(
        (&found[0]["haul"], &found[499]["haul"]),
        (&json!("h200"), &json!("h191"))
    );
    let full = cost(&mut database);
    // Fifty times less than reading all of them for each haul.
    assert!(full < 500 * 100, "{full}");
}

#[test]
fn free_parts_are_at_most_two_mebibytes() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let owner = fill_board(&mut database);
    database
        .connection
        .execute(
            "UPDATE haul_parts SET holder = NULL,
                 stops = replace(stops, 'Quartz', ?1)",
            ["q".repeat(20_000)],
        )
        .unwrap();
    let found = free(&mut database, &owner);
    let bytes = json!(found).to_string().len();
    assert!(found.len() < 500, "{}", found.len());
    // As many as fit, and not one more.
    let one = bytes / found.len();
    assert!(
        bytes <= 2 * 1024 * 1024 && bytes + one > 2 * 1024 * 1024,
        "{bytes}"
    );
}
