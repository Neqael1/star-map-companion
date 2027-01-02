//! Hauls in the database: updates, limits, deleted accounts and restores. All
//! times are given, so nothing here depends on how fast the machine is.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::*;

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;

fn stop(place: &str, amount: Value) -> Value {
    json!({
        "place": { "id": place, "name": place.to_uppercase() },
        "cargo": [{ "commodity": "Quartz", "amount": amount }],
        "boxes": [], "done": false,
    })
}

/// So many parts, each with a pickup and a delivery.
fn haul(key: &str, parts: usize, mine: bool) -> Value {
    let part = json!({
        "pickups": [stop("area18", json!(8))],
        "deliveries": [stop("lorville", json!(8))],
        "mine": mine,
    });
    json!({ "key": key, "title": "Quartz", "note": null, "contract": null,
            "parts": vec![part; parts] })
}

fn read(haul: Value) -> NewHaul {
    serde_json::from_value(haul).unwrap()
}

fn post(database: &mut Database, by: &str, key: &str, parts: usize, now: u64) -> Haul {
    let posted = database.post_haul(by, read(haul(key, parts, false)), now);
    let (haul, is_new) = posted.unwrap_or_else(|problem| panic!("{key}: {problem:?}"));
    assert!(is_new);
    haul
}

fn progress(claim: &str, pickup: bool, delivery: bool) -> Progress {
    let (pickups, deliveries) = (vec![pickup], vec![delivery]);
    Progress {
        claim: claim.into(),
        pickups,
        deliveries,
        version: None,
    }
}

/// Take a part and report how far it is. Returns the claim.
fn fly(database: &mut Database, by: &str, haul: &Haul, part: usize, done: [bool; 2]) -> String {
    let part = &haul.parts[part].id;
    let claimed = database.claim_part(by, &haul.id, part, NOW).unwrap();
    let theirs = claimed.parts.into_iter().find(|it| it.id == *part);
    let claim = theirs.unwrap().claim.unwrap();
    let progress = progress(&claim, done[0], done[1]);
    let sent = database.set_progress(by, &haul.id, part, &progress, NOW);
    sent.unwrap();
    claim
}

/// A haul and the part of it that is already on its way, both of `by`.
pub fn flown_by(database: &mut Database, by: &str) -> (String, String) {
    let haul = post(database, by, "key", 1, NOW);
    fly(database, by, &haul, 0, [true, false]);
    (haul.id, haul.parts[0].id.clone())
}

/// The haul as JSON, as `by` sees it.
fn seen(database: &mut Database, by: &str, id: &str) -> Value {
    serde_json::to_value(database.haul(by, id).unwrap()).unwrap()
}

fn board(database: &mut Database, by: &str) -> Value {
    serde_json::to_value(database.hauls(by).unwrap()).unwrap()
}

fn revision(database: &Database) -> u64 {
    database.haul_revision().unwrap()
}

/// Every text in every table that is `text`.
fn mentions(database: &Database, text: &str) -> Vec<String> {
    let tables = "SELECT name FROM sqlite_schema WHERE type = 'table'";
    let mut found = Vec::new();
    for table in column::<String>(database, tables) {
        let columns = format!("SELECT name FROM pragma_table_info('{table}')");
        for name in column::<String>(database, &columns) {
            let query = format!("SELECT count(*) FROM {table} WHERE {name} = '{text}'");
            if column::<u32>(database, &query) != [0] {
                found.push(format!("{table}.{name}"));
            }
        }
    }
    found
}

#[test]
fn officers_look_after_hauls_from_the_update_on() {
    let all = r#"["invite","remove_members","assign_ranks","view_log"]"#;
    for (change, expected) in [
        // As it was made.
        ("", Some(6)),
        // Another name and other permissions, but still the same rank.
        (
            "UPDATE ranks SET name = 'Quartermaster', permissions = '[\"invite\"]'
             WHERE id = 'officer'",
            Some(3),
        ),
        (
            "UPDATE ranks SET permissions = '[]' WHERE id = 'officer'",
            Some(2),
        ),
        ("DELETE FROM ranks WHERE id = 'officer'", None),
    ] {
        let folder = Folder::new();
        let old = open_version(&folder, 4);
        old.connection.execute_batch(change).unwrap();
        old.connection
            .execute_batch(&format!(
                "INSERT INTO accounts VALUES
                     ('a0', '90000', 'player0', 'owner', {NOW}, 0, 'member', 1, 0),
                     ('a1', '90001', 'player1', 'member', {NOW}, 0, 'member', 0, 0);
                 INSERT INTO ranks VALUES ('other', 'Officers', '{all}', 7);"
            ))
            .unwrap();
        drop(old);
        assert!(backups(&folder).is_empty());

        let mut database = open(&folder);
        let made = backups(&folder);
        assert_eq!(made, ["community-2026-12-27-120000-before-v8.db"]);
        let ranks = database.ranks("a0").unwrap();
        let permissions = |id: &str| {
            let rank = ranks.iter().find(|rank| rank.id == id)?;
            let shown = serde_json::to_value(rank).unwrap();
            Some(shown["permissions"].as_array().unwrap().clone())
        };
        let officer = permissions("officer");
        assert_eq!(officer.as_ref().map(Vec::len), expected, "{change}");
        assert!(officer.is_none_or(|all| all.contains(&json!("manage_hauls"))));
        // Nobody else, whatever they are called.
        assert_eq!(permissions("other").unwrap().len(), 4);
        assert_eq!(permissions("member").unwrap().len(), 0);
        assert!(!database.is_visible("a1").unwrap());

        // The backup is as it was before, and can be put back.
        let backup = Connection::open(folder.0.join(BACKUPS).join(&made[0])).unwrap();
        assert_eq!(version(&backup).unwrap(), 4);
        drop(backup);
        post(&mut database, "a1", "key", 1, NOW);
        let before = revision(&database);
        drop(database);
        restore(&folder.0, &made[0], NOW + SECOND).unwrap();
        let mut database = open(&folder);
        assert_eq!(board(&mut database, "a1")["open"], json!([]));
        assert!(revision(&database) > before);
        post(&mut database, "a1", "key", 1, NOW);
    }
}

#[test]
fn an_older_app_takes_nothing_away_that_it_does_not_know() {
    use Permission::{Invite, ManageHauls, ManageOperations, ViewLog};
    let folder = Folder::new();
    let mut database = open(&folder);
    let owner = join(&mut database, 0).1.id;
    let first = Permissions::from(Permission::FIRST);
    let all = &first | &[ManageHauls].into();
    let newest = &all | &[ManageOperations].into();
    let mut save = |given: &[Permission], knows: &Permissions| {
        let given = given.iter().copied().collect();
        let saved = database.change_rank(&owner, "officer", "Officer", &given, knows, NOW);
        let saved = serde_json::to_value(saved.unwrap()).unwrap();
        serde_json::from_value::<Permissions>(saved["permissions"].clone()).unwrap()
    };
    let later = [ManageHauls, ManageOperations];
    let with = |given: Permission| [given, later[0], later[1]].into();
    assert_eq!(save(&[Invite], &first), with(Invite));
    assert_eq!(save(&[ViewLog], &first), with(ViewLog));
    // From before there were operations, but with hauls.
    assert_eq!(save(&[ViewLog], &all), [ViewLog, ManageOperations].into());
    assert_eq!(save(&[ViewLog], &newest), [ViewLog].into());
    // Nor does it give what it can't have meant.
    assert_eq!(save(&[Invite, ManageHauls], &first), [Invite].into());
    assert_eq!(save(&[ManageOperations], &all), Permissions::new());
    assert_eq!(save(&[ManageHauls], &newest), [ManageHauls].into());
    assert_eq!(save(&[], &Permissions::new()), [ManageHauls].into());
}

#[test]
fn each_member_has_ten_open_hauls_and_all_together_two_hundred() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let members: Vec<_> = (0..21).map(|n| join(&mut database, n).1.id).collect();
    let mut hauls = Vec::new();
    for member in &members[..20] {
        for number in 0..10 {
            hauls.push(post(&mut database, member, &format!("k{number}"), 1, NOW));
        }
    }
    let before = revision(&database);
    let later = NOW + DAY;
    let first = &members[0];
    for (by, key, limit) in [
        (first, "k10", "You already have 10"),
        (&members[20], "k0", "200 open hauls"),
    ] {
        let refused = database.post_haul(by, read(haul(key, 1, false)), later);
        assert!(
            matches!(refused, Err(Problem::NotAllowed(told)) if told.contains(limit)),
            "{refused:?}"
        );
    }
    // Asking for one of them again is no new one.
    let (again, is_new) = database
        .post_haul(first, read(haul("k3", 1, false)), later)
        .unwrap();
    assert_eq!((again.id.as_str(), is_new), (&*hauls[3].id, false));
    assert_eq!(revision(&database), before);
    let all = board(&mut database, first);
    assert_eq!(all["open"].as_array().unwrap().len(), 200);
    assert_eq!(all["closed"], json!([]));

    let id = &hauls[3].id;
    database
        .close_haul(first, id, Outcome::Cancelled, later)
        .unwrap();
    // Also the one that is closed by now.
    let again = database.post_haul(first, read(haul("k3", 1, false)), later);
    let (again, is_new) = again.unwrap();
    assert!(!is_new && again.closed_at == Some(later) && again.id == *id);
    post(&mut database, &members[20], "k0", 1, later);
}

#[test]
fn posting_and_changing_too_often_has_to_wait() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, member] = [0, 1].map(|number| join(&mut database, number).1.id);
    let mut posted = Vec::new();
    for number in 0..10 {
        posted.push(post(&mut database, &member, &format!("k{number}"), 1, NOW));
    }
    // Closing is a change of another kind, and makes room below ten.
    for haul in &posted[..5] {
        let closed = database.close_haul(&member, &haul.id, Outcome::Delivered, NOW);
        closed.unwrap();
    }
    let mut again = |by: &str, key: &str, now| {
        let posted = database.post_haul(by, read(haul(key, 1, false)), now);
        posted.map(|(_, is_new)| is_new)
    };
    assert_eq!(again(&member, "k10", NOW), Err(Problem::RateLimited(60)));
    let soon = NOW + MINUTE / 2;
    assert_eq!(again(&member, "k10", soon), Err(Problem::RateLimited(30)));
    // What is there already costs nothing, and neither do others.
    assert_eq!(again(&member, "k9", NOW), Ok(false));
    assert_eq!(again(&owner, "k10", NOW), Ok(true));
    assert_eq!(again(&member, "k10", NOW + MINUTE), Ok(true));
    let refused = again(&member, "k11", NOW + MINUTE);
    assert_eq!(refused, Err(Problem::RateLimited(60)));

    // 55 of 60 changes are left.
    let (haul, part) = (&posted[9], &posted[9].parts[0].id);
    for number in 0..55 {
        let changed = if number % 2 == 0 {
            database.claim_part(&member, &haul.id, part, NOW)
        } else {
            database.free_part(&member, &haul.id, part, None, None, NOW)
        };
        changed.unwrap_or_else(|problem| panic!("{number}: {problem:?}"));
    }
    let before = (revision(&database), seen(&mut database, &member, &haul.id));
    let claim = before.1["parts"][0]["claim"].as_str().unwrap().to_owned();
    let refused = Problem::RateLimited(2);
    let done = progress(&claim, true, false);
    for (what, result) in [
        database.free_part(&member, &haul.id, part, None, None, NOW),
        database.set_progress(&member, &haul.id, part, &done, NOW),
        database.close_haul(&member, &haul.id, Outcome::Cancelled, NOW),
        database.claim_part(&member, &posted[8].id, &posted[8].parts[0].id, NOW),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(result.err(), Some(refused), "{what}");
    }
    // What changes nothing is still answered.
    let same = progress(&claim, false, false);
    database.claim_part(&member, &haul.id, part, NOW).unwrap();
    database
        .set_progress(&member, &haul.id, part, &same, NOW)
        .unwrap();
    let after = (revision(&database), seen(&mut database, &member, &haul.id));
    assert_eq!(before, after);
    let later = NOW + 2 * SECOND;
    database
        .set_progress(&member, &haul.id, part, &done, later)
        .unwrap();
    let refused = database.free_part(&member, &haul.id, part, None, None, later);
    assert_eq!(refused.err(), Some(Problem::RateLimited(2)));
}

#[test]
fn whoever_is_gone_leaves_no_haul_behind_and_no_name() {
    for removed in [false, true] {
        let folder = Folder::new();
        let mut database = open(&folder);
        let [owner, gone, other] = [0, 1, 2].map(|number| join(&mut database, number).1.id);
        // Of the one who goes: open, and with a part each of theirs and another's.
        let own = post(&mut database, &gone, "own", 3, NOW);
        fly(&mut database, &gone, &own, 0, [true, false]);
        fly(&mut database, &other, &own, 1, [true, false]);
        let own_closed = post(&mut database, &gone, "closed", 1, NOW);
        fly(&mut database, &gone, &own_closed, 0, [true, true]);
        // Of somebody else, in which they fly parts.
        let shared = post(&mut database, &other, "shared", 3, NOW);
        let old_claim = fly(&mut database, &gone, &shared, 0, [true, true]);
        fly(&mut database, &gone, &shared, 1, [true, false]);
        fly(&mut database, &other, &shared, 2, [true, true]);
        let ended = post(&mut database, &other, "ended", 2, NOW);
        fly(&mut database, &gone, &ended, 0, [true, true]);
        database
            .close_haul(&other, &ended.id, Outcome::Delivered, NOW)
            .unwrap();
        // Nothing to do with them.
        let apart = post(&mut database, &owner, "apart", 1, NOW);
        fly(&mut database, &other, &apart, 0, [true, false]);

        let see = |database: &mut Database, haul: &Haul| seen(database, &other, &haul.id);
        let before: Vec<_> = [&own, &own_closed, &shared, &ended, &apart]
            .map(|haul| see(&mut database, haul))
            .into();
        let revision_before = revision(&database);
        let later = NOW + MINUTE;
        if removed {
            database.remove_account(&owner, &gone, later).unwrap();
        } else {
            database.delete_own_account(&gone, later).unwrap();
        }

        let expected = if removed { vec!["blocked.id"] } else { vec![] };
        let mut found = mentions(&database, &gone);
        // The log goes on naming those who were removed.
        found.retain(|place| !(removed && place.starts_with("activity.")));
        assert_eq!(found, expected);
        assert!(mentions(&database, &old_claim).is_empty());
        assert_eq!(revision(&database), revision_before + 1);

        let nobody = |part: &mut Value| {
            part["holder"] = Value::Null;
            part["claim"] = Value::Null;
        };
        let fresh = |part: &mut Value| {
            for stop in ["pickups", "deliveries"] {
                part[stop][0]["done"] = json!(false);
            }
        };
        let raised = |haul: &Value| json!(haul["version"].as_u64().unwrap() + 1);
        let mut expected = before.clone();
        for haul in &mut expected[..4] {
            haul["version"] = raised(haul);
        }
        let own_now = &mut expected[0];
        own_now["poster"] = Value::Null;
        own_now["outcome"] = json!("cancelled");
        own_now["closed_at"] = json!(later);
        nobody(&mut own_now["parts"][0]);
        fresh(&mut own_now["parts"][0]);
        // What is over stays as it was, without the name.
        expected[1]["poster"] = Value::Null;
        nobody(&mut expected[1]["parts"][0]);
        for part in 0..2 {
            nobody(&mut expected[2]["parts"][part]);
            fresh(&mut expected[2]["parts"][part]);
        }
        nobody(&mut expected[3]["parts"][0]);
        let after: Vec<_> = [&own, &own_closed, &shared, &ended, &apart]
            .map(|haul| see(&mut database, haul))
            .into();
        assert_eq!(after, expected);

        // Somebody else can go on with the parts.
        let part = &shared.parts[0].id;
        database
            .claim_part(&owner, &shared.id, part, later)
            .unwrap();
        let counts = board(&mut database, &owner);
        let of = |list: &str, id: &str| {
            let list = counts[list].as_array().unwrap().iter();
            let haul = list.clone().find(|haul| haul["id"] == id).unwrap();
            ["parts", "free", "picked_up", "delivered", "mine"]
                .map(|count| haul[count].as_u64().unwrap())
        };
        assert_eq!(of("open", &shared.id), [3, 1, 0, 1, 1]);
        assert_eq!(of("closed", &own_closed.id), [1, 0, 0, 1, 0]);
        assert_eq!(of("closed", &ended.id), [2, 1, 0, 1, 0]);
        // Whoever has nothing to do with hauls changes nothing about them.
        let before = revision(&database);
        let late = join(&mut database, 9).1.id;
        database.delete_own_account(&late, later).unwrap();
        assert_eq!(revision(&database), before);
    }
}

#[test]
fn a_deleted_accounts_hauls_leave_no_trace_of_it_in_the_files() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let gone = join(&mut database, 1).1.id;
    let haul = post(&mut database, &gone, "the-key-they-used", 1, NOW);
    let claim = fly(&mut database, &gone, &haul, 0, [true, false]);
    let found = |text: &str| {
        [DATABASE, "community.db-wal"].iter().any(|name| {
            let bytes = fs::read(folder.0.join(name)).unwrap_or_default();
            let mut parts = bytes.windows(text.len());
            parts.any(|part| part == text.as_bytes())
        })
    };
    database.tidy(NOW).unwrap();
    assert!(found(&gone) && found(&claim) && found("the-key-they-used"));
    database.delete_own_account(&gone, NOW).unwrap();
    database.tidy(NOW).unwrap();
    assert!(!found(&gone) && !found(&claim) && !found("the-key-they-used"));
    assert!(found(&haul.id));
}

#[test]
fn closed_hauls_are_deleted_after_thirty_days() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let owner = join(&mut database, 0).1.id;
    let [closed, open_one] = ["a", "b"].map(|key| post(&mut database, &owner, key, 2, NOW));
    let ended = NOW + DAY;
    database
        .close_haul(&owner, &closed.id, Outcome::Cancelled, ended)
        .unwrap();
    let before = revision(&database);
    database.tidy(ended + 30 * DAY - 1).unwrap();
    assert_eq!(revision(&database), before);
    assert!(database.haul(&owner, &closed.id).is_ok());
    database.tidy(ended + 30 * DAY).unwrap();
    let gone = database.haul(&owner, &closed.id);
    assert_eq!(gone.err(), Some(Problem::NotFound));
    assert_eq!(revision(&database), before + 1);
    let parts: Vec<u32> = column(&database, "SELECT count(*) FROM haul_parts");
    assert_eq!(parts, [2]);
    // However long it takes, an open one stays.
    database.tidy(NOW + 400 * DAY).unwrap();
    assert!(database.haul(&owner, &open_one.id).is_ok());
    assert_eq!(revision(&database), before + 1);
}

#[test]
fn only_so_many_closed_hauls_are_kept_and_fewer_are_listed() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let owner = join(&mut database, 0).1.id;
    let fill =
        "WITH RECURSIVE number (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number LIMIT 1003)
         INSERT INTO hauls (id, posted_at, closed_at, outcome, title, origins, destinations)
         SELECT 'h' || n, ?1, ?1 + n, 'delivered', 'Old', '[]', '[]' FROM number";
    database.connection.execute(fill, [NOW]).unwrap();
    let parts = "INSERT INTO haul_parts (id, haul, position, pickups_done, deliveries_done, stops)
         SELECT 'p' || number, number, 0, '', '1', '{}' FROM hauls";
    database.connection.execute(parts, []).unwrap();
    let kept = post(&mut database, &owner, "open", 1, NOW);
    database.tidy(NOW + DAY).unwrap();
    let left: Vec<String> = column(
        &database,
        "SELECT id FROM hauls WHERE outcome IS NOT NULL ORDER BY closed_at",
    );
    assert_eq!((left.len(), &*left[0]), (1000, "h4"));
    let shown = board(&mut database, &owner);
    let closed = shown["closed"].as_array().unwrap();
    assert_eq!((closed.len(), &closed[0]["id"]), (50, &json!("h1003")));
    assert_eq!(closed[49]["id"], "h954");
    assert_eq!(shown["open"][0]["id"], *kept.id);
}

/// Closed hauls of `poster`, or of nobody: the first of them `at`, and each of
/// the others a millisecond later.
fn fill(database: &Database, name: &str, poster: Option<&str>, count: u32, at: u64) {
    let query = "WITH RECURSIVE number (n) AS
             (SELECT 0 UNION ALL SELECT n + 1 FROM number LIMIT ?3)
         INSERT INTO hauls (id, poster, posted_at, closed_at, outcome, title, origins,
             destinations)
         SELECT ?1 || n, ?2, ?4, ?4 + n, 'delivered', 'Old', '[]', '[]' FROM number";
    let values = params![name, poster, count, at];
    database.connection.execute(query, values).unwrap();
}

/// The IDs of the closed hauls of `poster`, oldest first.
fn closed_of(database: &Database, poster: Option<&str>) -> Vec<String> {
    let whose = poster.map_or("IS NULL".into(), |id| format!("= '{id}'"));
    let query = format!(
        "SELECT id FROM hauls WHERE closed_at IS NOT NULL AND poster {whose}
         ORDER BY closed_at, number"
    );
    column(database, &query)
}

#[test]
fn nobody_pushes_out_what_others_have_closed() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [busy, other] = [0, 1].map(|number| join(&mut database, number).1.id);
    // Older than all that the busy one has closed.
    fill(&database, "other", Some(&other), 50, NOW);
    fill(&database, "gone", None, 100, NOW);
    fill(&database, "busy", Some(&busy), 50, NOW + MINUTE);
    let others = [Some(&*other), None].map(|poster| closed_of(&database, poster));

    // Each way to close one makes room at once.
    let later = NOW + DAY;
    let mut closed = Vec::new();
    let by_hand = post(&mut database, &busy, "by-hand", 1, later);
    let flown = post(&mut database, &busy, "flown", 1, later);
    let cancelled = Outcome::Cancelled;
    database
        .close_haul(&busy, &by_hand.id, cancelled, later)
        .unwrap();
    closed.push(by_hand.id);
    assert_eq!(closed_of(&database, Some(&busy)).len(), 50);
    let part = &flown.parts[0].id;
    let claimed = database.claim_part(&other, &flown.id, part, later).unwrap();
    let done = progress(claimed.parts[0].claim.as_ref().unwrap(), true, true);
    let last = database.set_progress(&other, &flown.id, part, &done, later + 1);
    assert_eq!(last.unwrap().outcome, Some(Outcome::Delivered));
    closed.push(flown.id);
    assert_eq!(closed_of(&database, Some(&busy)).len(), 50);
    let mut at_once = haul("at-once", 1, true);
    for stops in ["pickups", "deliveries"] {
        at_once["parts"][0][stops][0]["done"] = json!(true);
    }
    let (at_once, _) = database.post_haul(&busy, read(at_once), later + 2).unwrap();
    assert_eq!(at_once.outcome, Some(Outcome::Delivered));
    closed.push(at_once.id);
    let left = closed_of(&database, Some(&busy));
    assert_eq!((left.len(), &*left[0]), (50, "busy3"));
    assert_eq!(left[47..], closed);

    // With the clock set back it is the oldest, but whoever closes it sees it.
    let early = post(&mut database, &busy, "early", 1, NOW);
    let answer = database.close_haul(&busy, &early.id, cancelled, NOW);
    assert_eq!(answer.unwrap().outcome, Some(cancelled));
    assert!(database.haul(&busy, &early.id).is_ok());

    // Nobody else has lost anything, and the tidying agrees.
    database.tidy(later).unwrap();
    let after = [Some(&*other), None].map(|poster| closed_of(&database, poster));
    assert_eq!(after, others);
}

#[test]
fn a_new_account_makes_no_room_for_more_closed_hauls() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    for round in 1..=4 {
        let id = join(&mut database, round).1.id;
        let at = NOW + u64::from(round) * MINUTE;
        fill(&database, &format!("{round}-"), Some(&id), 50, at);
        let open_one = post(&mut database, &id, "open", 1, at);
        let before = revision(&database);
        database.delete_own_account(&id, at + SECOND).unwrap();
        assert_eq!(revision(&database), before + 1);
        let left = closed_of(&database, None);
        // The one that was open is closed with the account, and counts too.
        assert_eq!(left.len(), if round == 1 { 51 } else { 100 });
        assert_eq!(left.last(), Some(&open_one.id));
    }
    // Two rounds of 51, less the oldest two.
    assert_eq!(closed_of(&database, None)[0], "3-2");
    let parts: Vec<u32> = column(&database, "SELECT count(*) FROM haul_parts");
    assert_eq!(parts, [2]);
}

#[test]
fn the_revision_never_goes_back() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let owner = join(&mut database, 0).1.id;
    assert_eq!(revision(&database), 1);
    let kept = post(&mut database, &owner, "a", 1, NOW);
    assert_eq!(revision(&database), 2);
    drop(database);
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = backups(&folder)[0].clone();

    // A restart, and nothing left that was counted.
    let mut database = open(&folder);
    assert_eq!(revision(&database), 2);
    fly(&mut database, &owner, &kept, 0, [true, true]);
    for number in 0..5 {
        post(&mut database, &owner, &format!("b{number}"), 1, NOW);
    }
    let reached = revision(&database);
    assert_eq!(reached, 2 + 2 + 5);
    database
        .connection
        .execute("DELETE FROM hauls", [])
        .unwrap();
    // As after a crash, so that some of this is only in SQLite's log.
    std::mem::forget(database);
    assert_eq!(revision(&open(&folder)), reached);

    // An older database put back goes on above what apps have seen.
    restore(&folder.0, &backup, NOW + SECOND).unwrap();
    let mut database = open(&folder);
    assert_eq!(revision(&database), reached + 1);
    assert_eq!(board(&mut database, &owner)["open"][0]["free"], 1);
    drop(database);
    // Also when that can't be read any more.
    fs::write(folder.0.join(DATABASE), "nonsense ".repeat(1000)).unwrap();
    restore(&folder.0, &backup, NOW + 2 * SECOND).unwrap();
    assert!(revision(&open(&folder)) > reached + 1_000);
}

#[test]
fn each_restore_starts_a_new_epoch() {
    let folder = Folder::new();
    let epoch = |database: &Database| {
        let epochs: Vec<String> = column(database, "SELECT epoch FROM haul_revision");
        epochs[0].clone()
    };
    // From before there were hauls.
    drop(open_version(&folder, 4));
    let mut database = open(&folder);
    let old = backups(&folder)[0].clone();
    let owner = join(&mut database, 0).1.id;
    let haul = post(&mut database, &owner, "a", 1, NOW);
    let first = epoch(&database);
    assert_eq!(first.len(), 32);
    drop(database);
    back_up_daily(&folder.0, NOW).unwrap();
    let made = backups(&folder);
    let new = made.iter().find(|name| **name != old).unwrap().clone();

    // Neither a restart nor a change starts one.
    let mut database = open(&folder);
    fly(&mut database, &owner, &haul, 0, [true, false]);
    database.tidy(NOW).unwrap();
    drop(database);
    assert_eq!(epoch(&open(&folder)), first);

    let mut known = vec![first];
    for (backup, later) in [(&new, 1), (&new, 2), (&old, 3), (&old, 4), (&new, 5)] {
        restore(&folder.0, backup, NOW + later * MINUTE).unwrap();
        let mut database = open(&folder);
        let now = epoch(&database);
        assert!(!known.contains(&now), "{backup}");
        if backup == &new {
            assert_eq!(board(&mut database, &owner)["epoch"], now);
            assert_eq!(seen(&mut database, &owner, &haul.id)["epoch"], now);
        }
        drop(database);
        assert_eq!(epoch(&open(&folder)), now);
        known.push(now);
    }
}

#[test]
fn a_restore_gives_no_haul_back_to_whoever_is_gone() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, left, removed] = [0, 1, 2].map(|number| join(&mut database, number).1.id);
    let of_left = post(&mut database, &left, "a", 2, NOW);
    let of_removed = post(&mut database, &removed, "b", 2, NOW);
    let of_owner = post(&mut database, &owner, "c", 2, NOW);
    fly(&mut database, &left, &of_owner, 0, [true, false]);
    fly(&mut database, &removed, &of_owner, 1, [true, true]);
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = backups(&folder)[0].clone();
    database.delete_own_account(&left, NOW).unwrap();
    remove(&mut database, &removed);
    let reached = revision(&database);
    drop(database);

    // Also without the list, as far as the replaced database knows of it.
    for with_list in [true, false] {
        if !with_list {
            fs::remove_file(folder.0.join(REMOVED)).unwrap();
        }
        restore(&folder.0, &backup, NOW + 2 * SECOND).unwrap();
        let mut database = open(&folder);
        assert!(revision(&database) > reached);
        let own = seen(&mut database, &owner, &of_removed.id);
        assert_eq!(own["outcome"], "cancelled");
        assert_eq!(own["poster"], Value::Null);
        let shared = seen(&mut database, &owner, &of_owner.id);
        assert_eq!(shared["parts"][1]["holder"], Value::Null);
        assert_eq!(shared["parts"][1]["deliveries"][0]["done"], false);
        assert_eq!(shared["closed_at"], Value::Null);
        let own = seen(&mut database, &owner, &of_left.id);
        assert_eq!(own["outcome"] == "cancelled", with_list);
        assert_eq!(shared["parts"][0]["holder"].is_null(), with_list);
        assert_eq!(mentions(&database, &left).is_empty(), with_list);
        if with_list {
            // The log goes on naming those who were removed.
            let mut found = mentions(&database, &removed);
            found.retain(|place| !place.starts_with("activity."));
            assert_eq!(found, ["blocked.id"]);
        }
    }
}

/// What the board looks like at its fullest, with parts of all kinds.
#[test]
fn a_full_board_is_counted_right() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let members: Vec<_> = (0..20).map(|n| join(&mut database, n).1.id).collect();
    // As much as fits in one request.
    let many_stops = |mine: bool| {
        let cargo = json!({ "commodity": "Agricultural Supplies", "amount": 1000 });
        let mut stop = stop("a-place-with-a-name", json!(1));
        stop["cargo"] = json!(vec![cargo; 6]);
        json!({ "pickups": vec![stop.clone(); 3], "deliveries": vec![stop; 3], "mine": mine })
    };
    for (number, member) in members.iter().enumerate() {
        for key in 0..10 {
            let parts: Vec<_> = (0..50).map(|part| many_stops(part % 5 == 0)).collect();
            let mut posted = haul(&format!("k{key}"), 0, false);
            posted["parts"] = json!(parts);
            assert!(posted.to_string().len() <= 128 * 1024);
            let now = NOW + number as u64 * SECOND + key;
            let (haul, _) = database.post_haul(member, read(posted), now).unwrap();
            let claim = haul.parts[0].claim.clone().unwrap();
            let progress = Progress {
                claim,
                pickups: vec![true; 3],
                deliveries: vec![key % 2 == 0; 3],
                version: None,
            };
            let part = &haul.parts[0].id;
            database
                .set_progress(member, &haul.id, part, &progress, now)
                .unwrap();
        }
    }
    let started = std::time::Instant::now();
    let board = board(&mut database, &members[3]);
    let size = board.to_string().len();
    println!("{:?} for a list of {size} bytes", started.elapsed());
    let open = board["open"].as_array().unwrap();
    assert_eq!(open.len(), 200);
    assert!(size < 200 * 1024, "{size}");
    for (at, haul) in open.iter().enumerate() {
        let (member, key) = (19 - at / 10, 9 - at % 10);
        assert_eq!(haul["poster"]["id"], *members[member]);
        let delivered = u64::from(key % 2 == 0);
        let counts = ["parts", "free", "picked_up", "delivered", "mine"];
        let expected = [
            50,
            40,
            1 - delivered,
            delivered,
            if member == 3 { 10 } else { 0 },
        ];
        assert_eq!(counts.map(|count| haul[count].as_u64().unwrap()), expected);
        assert_eq!(haul["scu"], 50 * 3 * 6 * 1000);
        assert_eq!(haul["from"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn posting_pushes_nothing_else_out_of_the_log() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, member] = [0, 1].map(|number| join(&mut database, number).1.id);
    // As many as somebody may cause in a day, whatever it is.
    for number in 0..300 {
        let now = NOW + number * MINUTE;
        let haul = post(&mut database, &member, &format!("k{number}"), 1, now);
        let closed = database.close_haul(&member, &haul.id, Outcome::Cancelled, now);
        closed.unwrap();
    }
    let now = NOW + 300 * MINUTE;
    let refused = database.post_haul(&member, read(haul("more", 1, false)), now);
    assert_eq!(refused.err(), Some(Problem::RateLimited(60 * 60)));
    // One's own claims and hauls are no matter for the log.
    let haul = post(&mut database, &owner, "a", 1, now);
    let part = &haul.parts[0].id;
    database.claim_part(&member, &haul.id, part, now).unwrap();
    database
        .free_part(&member, &haul.id, part, None, None, now)
        .unwrap();
    let kinds: Vec<String> = column(
        &database,
        "SELECT DISTINCT kind FROM activity ORDER BY kind",
    );
    assert_eq!(
        kinds,
        ["haul_posted", "invite_made", "joined", "owner_made"]
    );

    let fill =
        "WITH RECURSIVE number (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number LIMIT 6000)
                INSERT INTO activity (at, kind, detail) SELECT ?1, 'haul_posted', '{}' FROM number";
    database.connection.execute(fill, [NOW]).unwrap();
    database.tidy(now).unwrap();
    let count = |kinds: &str| {
        let query = format!("SELECT count(*) FROM activity WHERE kind {kinds} 'haul_posted'");
        column::<u32>(&database, &query)[0]
    };
    assert_eq!((count("="), count("<>")), (5000, 4));
}

/// Also when a request was let through while its account was still there.
#[test]
fn hauls_are_for_those_who_are_still_members() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let owner = join(&mut database, 0).1.id;
    let gone = join(&mut database, 1).1.id;
    let (id, part) = flown_by(&mut database, &owner);
    database.delete_own_account(&gone, NOW).unwrap();
    let before = revision(&database);
    let nothing = progress("", true, true);
    for (number, result) in [
        database.hauls(&gone).map(drop),
        database.haul(&gone, &id).map(drop),
        database
            .post_haul(&gone, read(haul("k", 1, true)), NOW)
            .map(drop),
        database.claim_part(&gone, &id, &part, NOW).map(drop),
        database
            .free_part(&gone, &id, &part, None, None, NOW)
            .map(drop),
        database
            .set_progress(&gone, &id, &part, &nothing, NOW)
            .map(drop),
        database
            .close_haul(&gone, &id, Outcome::Delivered, NOW)
            .map(drop),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(result, Err(Problem::SignedOut), "{number}");
    }
    assert_eq!(revision(&database), before);
}

#[test]
fn an_open_haul_concerns_its_poster_and_whoever_has_a_part() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let members: Vec<_> = (0..5).map(|n| join(&mut database, n).1.id).collect();
    let [ada, bo, cy, di, ed] = &members[..] else {
        panic!()
    };
    let haul = post(&mut database, ada, "k", 4, NOW);
    let claim = fly(&mut database, bo, &haul, 0, [true, true]);
    fly(&mut database, bo, &haul, 1, [false, false]);
    fly(&mut database, cy, &haul, 2, [false, false]);
    // One that others have says nothing about this one.
    let other = post(&mut database, di, "k", 1, NOW);
    fly(&mut database, ed, &other, 0, [false, false]);
    let is = |database: &Database, expected: &[&String]| {
        let expected: HashSet<_> = expected.iter().map(|id| id.to_string()).collect();
        for by in &members {
            let concerns = database.concerned_by_haul(&haul.id, by);
            if expected.contains(by) {
                assert_eq!(concerns.unwrap(), expected);
            } else {
                assert_eq!(concerns.unwrap_err().describe().1, "not_allowed");
            }
        }
        let asked = database.concerned_by_open_haul(&haul.id).unwrap();
        assert_eq!(asked, Some(expected));
    };
    is(&database, &[ada, bo, cy]);
    let part = &haul.parts[2].id;
    database
        .free_part(ada, &haul.id, part, None, None, NOW)
        .unwrap();
    is(&database, &[ada, bo]);
    fly(&mut database, di, &haul, 2, [false, false]);
    is(&database, &[ada, bo, di]);
    database.delete_own_account(di, NOW).unwrap();
    is(&database, &[ada, bo]);

    // It is over for them, but nobody else is told more than before.
    let closed = database.close_haul(ada, &haul.id, Outcome::Cancelled, NOW);
    assert!(closed.unwrap().closed_at.is_some());
    for (by, code) in [
        (ada, "haul_closed"),
        (bo, "haul_closed"),
        (cy, "not_allowed"),
    ] {
        let refused = database.concerned_by_haul(&haul.id, by).unwrap_err();
        assert_eq!(refused.describe().1, code);
    }
    assert_eq!(database.concerned_by_open_haul(&haul.id), Ok(None));
    let gone = database.concerned_by_haul(&claim, ada);
    assert_eq!(gone, Err(Problem::NotFound));
    assert_eq!(database.concerned_by_open_haul(&claim), Ok(None));
}

#[path = "store_crew_tests.rs"]
mod crew;
