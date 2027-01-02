//! Operations in the database: places and reserve, limits, deleted accounts,
//! updates and restores. All times are given, so nothing here depends on how
//! fast the machine is.

use serde_json::{Value, json};

use super::*;

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const START: u64 = NOW + DAY;

/// Roles by name and places.
fn plan(starts_at: u64, roles: &[(&str, Option<u32>)]) -> Value {
    let roles: Vec<_> = roles
        .iter()
        .map(|(name, places)| json!({ "name": name, "places": places }))
        .collect();
    json!({ "title": "Salvage night", "description": null, "place": null,
            "starts_at": starts_at, "minutes": 120, "roles": roles })
}

fn new(key: &str, mut plan: Value) -> NewOperation {
    plan["key"] = json!(key);
    serde_json::from_value(plan).unwrap()
}

fn json_of(operation: Operation) -> Value {
    serde_json::to_value(operation).unwrap()
}

fn code<T>(result: Result<T, Problem>) -> &'static str {
    result.err().map_or("ok", |problem| problem.describe().1)
}

/// An operation of `by` that starts tomorrow.
fn make(database: &mut Database, by: &str, key: &str, roles: &[(&str, Option<u32>)]) -> Value {
    let made = database.create_operation(by, new(key, plan(START, roles)), NOW);
    let (operation, is_new) = made.unwrap_or_else(|problem| panic!("{key}: {problem:?}"));
    assert!(is_new);
    json_of(operation)
}

fn id(operation: &Value) -> &str {
    operation["id"].as_str().unwrap()
}

fn role(operation: &Value, number: usize) -> String {
    operation["roles"][number]["id"].as_str().unwrap().into()
}

fn seen(database: &mut Database, by: &str, operation: &Value) -> Value {
    json_of(database.operation(by, id(operation), NOW).unwrap())
}

fn say(
    database: &mut Database,
    by: &str,
    operation: &Value,
    signup: Value,
) -> Result<Value, Problem> {
    let mut signup = signup;
    if signup["starts_at"].is_null() {
        signup["starts_at"] = operation["starts_at"].clone();
    }
    let signup = serde_json::from_value(signup).unwrap();
    database
        .sign_up(by, id(operation), signup, NOW)
        .map(json_of)
}

fn going(database: &mut Database, by: &str, operation: &Value, number: usize) -> Value {
    let role = role(operation, number);
    let signup = json!({ "answer": "going", "role": role });
    say(database, by, operation, signup).unwrap()
}

/// The accounts that signed up, in the order they are listed, with their number
/// on the reserve list, or 0 for a place.
fn line(operation: &Value) -> Vec<(String, u64)> {
    let signups = operation["signups"].as_array().unwrap().iter();
    let signups = signups.map(|it| {
        let id = it["id"].as_str().unwrap().into();
        (id, it["reserve"].as_u64().unwrap_or(0))
    });
    signups.collect()
}

fn expect(list: &[(&String, u64)]) -> Vec<(String, u64)> {
    list.iter().map(|(id, it)| ((*id).clone(), *it)).collect()
}

/// As the edit form would send it back.
fn form(operation: &Value) -> Value {
    let roles = operation["roles"].as_array().unwrap().iter();
    let roles: Vec<_> = roles
        .map(|it| json!({ "id": it["id"], "name": it["name"], "places": it["places"] }))
        .collect();
    json!({
        "version": operation["version"], "title": operation["title"],
        "description": operation["description"], "place": operation["place"],
        "starts_at": operation["starts_at"], "minutes": operation["minutes"], "roles": roles,
    })
}

fn edit(
    database: &mut Database,
    by: &str,
    operation: &Value,
    form: Value,
) -> Result<Value, Problem> {
    let edit = serde_json::from_value(form).unwrap();
    database
        .edit_operation(by, id(operation), edit, NOW)
        .map(json_of)
}

fn members<const N: usize>(database: &mut Database) -> [String; N] {
    std::array::from_fn(|number| join(database, number as u32).1.id)
}

#[test]
fn places_and_reserve_follow_from_the_order_of_joining() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, bo, cy, di] = members(&mut database);
    let made = make(
        &mut database,
        &owner,
        "a",
        &[("Gunners", Some(1)), ("Pilots", None)],
    );
    going(&mut database, &bo, &made, 0);
    let after = going(&mut database, &cy, &made, 0);
    assert_eq!(line(&after), expect(&[(&bo, 0), (&cy, 1)]));
    assert_eq!(after["mine"]["reserve"], 1);
    assert_eq!(after["roles"][0]["going"], 2);
    let third = going(&mut database, &di, &made, 0);
    assert_eq!(third["mine"]["reserve"], 2);
    // Each reads their own.
    assert_eq!(
        seen(&mut database, &bo, &made)["mine"]["reserve"],
        Value::Null
    );
    assert_eq!(seen(&mut database, &cy, &made)["mine"]["reserve"], 1);
    assert_eq!(seen(&mut database, &owner, &made)["mine"], Value::Null);

    // Another ship keeps the turn, and so does asking for the same again.
    let ship = json!({ "answer": "going", "role": role(&made, 0), "ship": " Cutlass\u{202e} " });
    let after = say(&mut database, &bo, &made, ship).unwrap();
    assert_eq!(after["mine"]["ship"], "Cutlass");
    assert_eq!(line(&after), expect(&[(&bo, 0), (&cy, 1), (&di, 2)]));

    // Somebody leaves, and whoever is next moves up.
    database.remove_signup(&bo, id(&made), &bo, NOW).unwrap();
    let after = seen(&mut database, &di, &made);
    assert_eq!(line(&after), expect(&[(&cy, 0), (&di, 1)]));
    assert_eq!(after["mine"]["reserve"], 1);

    // Another role and back: to the end of the line.
    going(&mut database, &bo, &made, 0);
    going(&mut database, &cy, &made, 1);
    let after = going(&mut database, &cy, &made, 0);
    assert_eq!(line(&after), expect(&[(&di, 0), (&bo, 1), (&cy, 2)]));
    // The same after maybe or no.
    for answer in ["maybe", "no"] {
        let role = role(&made, 0);
        let said = json!({ "answer": answer, "role": role, "ship": "Aurora" });
        let after = say(&mut database, &di, &made, said).unwrap();
        assert_eq!(after["mine"]["role"], Value::Null);
        assert_eq!(after["mine"]["ship"].is_null(), answer == "no");
        assert_eq!(after["maybe"], u64::from(answer == "maybe"));
        assert_eq!(after["roles"][0]["going"], 2);
        let after = going(&mut database, &di, &made, 0);
        assert_eq!(after["mine"]["reserve"], 2, "{answer}");
        going(&mut database, &bo, &made, 1);
        going(&mut database, &bo, &made, 0);
    }
}

#[test]
fn an_edit_moves_places_and_takes_roles_away_but_nobody_out() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, bo, cy, di] = members(&mut database);
    let made = make(
        &mut database,
        &owner,
        "a",
        &[("Gunners", Some(2)), ("Pilots", Some(1))],
    );
    going(&mut database, &bo, &made, 0);
    going(&mut database, &cy, &made, 0);
    going(&mut database, &di, &made, 0);
    let now = seen(&mut database, &owner, &made);
    assert_eq!(now["version"], 1, "a sign-up is no new version");
    assert_eq!(now["changes"], 4);

    let mut fewer = form(&now);
    fewer["roles"][0]["places"] = json!(1);
    let after = edit(&mut database, &owner, &made, fewer).unwrap();
    assert_eq!(line(&after), expect(&[(&bo, 0), (&cy, 1), (&di, 2)]));
    assert_eq!(
        (&after["version"], &after["changes"]),
        (&json!(2), &json!(5))
    );
    let mut more = form(&after);
    more["roles"][0]["places"] = json!(3);
    let after = edit(&mut database, &owner, &made, more).unwrap();
    assert_eq!(line(&after), expect(&[(&bo, 0), (&cy, 0), (&di, 0)]));

    // Nothing different: no new version, and nothing to tell.
    let before = database.operation_revision().unwrap();
    let same = edit(&mut database, &owner, &made, form(&after)).unwrap();
    assert_eq!(same["version"], after["version"]);
    assert_eq!(database.operation_revision().unwrap(), before);
    // An edit made with an older one in front of somebody.
    let mut stale = form(&now);
    stale["title"] = json!("Other");
    let refused = edit(&mut database, &owner, &made, stale);
    assert_eq!(code(refused), "operation_changed");

    // The role is taken away: they stay, and need another.
    let mut without = form(&after);
    without["roles"].as_array_mut().unwrap().remove(0);
    let after = edit(&mut database, &owner, &made, without).unwrap();
    assert_eq!(line(&after), expect(&[(&bo, 0), (&cy, 0), (&di, 0)]));
    for signup in after["signups"].as_array().unwrap() {
        assert_eq!(
            (&signup["answer"], &signup["role"]),
            (&json!("going"), &Value::Null)
        );
    }
    assert_eq!(after["roles"].as_array().unwrap().len(), 1);
    assert_eq!(after["roles"][0]["going"], 0);
    let mine = seen(&mut database, &cy, &made)["mine"].clone();
    assert_eq!(
        (&mine["answer"], &mine["role"]),
        (&json!("going"), &Value::Null)
    );

    // Choosing again, they line up in the order they do that. Those who still
    // need one come after every role.
    going(&mut database, &di, &after, 0);
    let after = going(&mut database, &cy, &after, 0);
    assert_eq!(line(&after), expect(&[(&di, 0), (&cy, 1), (&bo, 0)]));

    // The one that is gone is told apart from one that never was.
    let gone = json!({ "answer": "going", "role": role(&made, 0) });
    let refused = say(&mut database, &bo, &made, gone);
    assert_eq!(code(refused), "operation_changed");
    for wrong in [json!("nothing"), Value::Null] {
        let signup = json!({ "answer": "going", "role": wrong });
        assert_eq!(code(say(&mut database, &bo, &made, signup)), "bad_request");
    }
    let mut wrong = form(&after);
    wrong["roles"][0]["id"] = json!(role(&made, 0));
    assert_eq!(
        code(edit(&mut database, &owner, &made, wrong)),
        "bad_request"
    );
    let mut twice = form(&after);
    let again = twice["roles"][0].clone();
    twice["roles"].as_array_mut().unwrap().push(again);
    twice["roles"][1]["name"] = json!("More pilots");
    assert_eq!(
        code(edit(&mut database, &owner, &made, twice)),
        "bad_request"
    );

    // Roles may swap names and places in the list, and keep who is in them.
    let mut swapped = form(&after);
    let roles = swapped["roles"].as_array_mut().unwrap();
    roles.insert(0, json!({ "name": "Medic", "places": null }));
    let swapped = edit(&mut database, &owner, &made, swapped).unwrap();
    assert_eq!(swapped["roles"][1]["id"], after["roles"][0]["id"]);
    assert_eq!(swapped["roles"][1]["going"], 2);
    assert_eq!(swapped["roles"][0]["going"], 0);
}

#[test]
fn a_new_start_is_asked_about_and_only_a_seen_one_is_answered() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, bo, cy] = members(&mut database);
    let made = make(&mut database, &owner, "a", &[("Gunners", Some(1))]);
    going(&mut database, &bo, &made, 0);
    going(&mut database, &cy, &made, 0);
    let mut later = form(&made);
    later["starts_at"] = json!(START + HOUR);
    let later = edit(&mut database, &owner, &made, later).unwrap();
    // Nobody is thrown out.
    assert_eq!(line(&later), expect(&[(&bo, 0), (&cy, 1)]));
    let mine = seen(&mut database, &bo, &made)["mine"].clone();
    assert_eq!(mine["signed_for"], START);

    // What was looked at before the move is refused.
    let role = role(&made, 0);
    let mut signup = json!({ "answer": "going", "role": role, "starts_at": START });
    let refused = say(&mut database, &bo, &made, signup.clone());
    assert_eq!(code(refused), "operation_changed");
    // Confirming keeps the turn.
    signup["starts_at"] = json!(START + HOUR);
    let confirmed = say(&mut database, &bo, &made, signup).unwrap();
    assert_eq!(confirmed["mine"]["signed_for"], START + HOUR);
    assert_eq!(line(&confirmed), expect(&[(&bo, 0), (&cy, 1)]));
}

#[test]
fn only_those_who_may_plan_or_change() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, officer, member, other] = members(&mut database);
    database
        .give_rank(&owner, &officer, "officer", NOW)
        .unwrap();
    let refused = database.create_operation(&member, new("m", plan(START, &[("A", None)])), NOW);
    assert_eq!(code(refused), "not_allowed");

    let theirs = make(&mut database, &officer, "a", &[("Gunners", None)]);
    going(&mut database, &member, &theirs, 0);
    let mut changed = form(&theirs);
    changed["title"] = json!("Mine now");
    for by in [&member, &other] {
        let refused = edit(&mut database, by, &theirs, changed.clone());
        assert_eq!(code(refused), "not_allowed");
        let refused = database.cancel_operation(by, id(&theirs), NOW);
        assert_eq!(code(refused), "not_allowed");
    }
    let refused = database.remove_signup(&other, id(&theirs), &member, NOW);
    assert_eq!(code(refused), "not_allowed");
    // One's own can be taken back, also by its ID.
    going(&mut database, &other, &theirs, 0);
    database
        .remove_signup(&other, id(&theirs), &other, NOW)
        .unwrap();

    // Whoever created it keeps looking after it without the permission.
    database.give_rank(&owner, &officer, "member", NOW).unwrap();
    let refused = database.create_operation(&officer, new("b", plan(START, &[("A", None)])), NOW);
    assert_eq!(code(refused), "not_allowed");
    // But is told again about what they made while they had it.
    let again = database.create_operation(&officer, new("a", plan(START, &[("A", None)])), NOW);
    assert!(!again.unwrap().1);
    database
        .remove_signup(&officer, id(&theirs), &member, NOW)
        .unwrap();
    assert_eq!(seen(&mut database, &member, &theirs)["mine"], Value::Null);
    let after = edit(&mut database, &officer, &theirs, changed).unwrap();
    assert_eq!(after["title"], "Mine now");
    // They may sign up again.
    going(&mut database, &member, &theirs, 0);
    let cancelled = database.cancel_operation(&officer, id(&theirs), NOW);
    assert_eq!(code(cancelled), "ok");
}

#[test]
fn over_or_cancelled_nothing_changes_any_more() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, bo, cy] = members(&mut database);
    for cancel in [true, false] {
        let key = if cancel { "c" } else { "o" };
        let made = make(&mut database, &owner, key, &[("Gunners", None)]);
        going(&mut database, &bo, &made, 0);
        let end = START + 2 * HOUR;
        let now = if cancel { NOW } else { end };
        if cancel {
            let first = database.cancel_operation(&owner, id(&made), NOW).unwrap();
            let first = json_of(first);
            assert_eq!(first["cancelled_at"], NOW);
            // Again is fine, and changes nothing, also once it is over.
            let revision = database.operation_revision().unwrap();
            for later in [NOW + SECOND, end + SECOND] {
                let again = database.cancel_operation(&owner, id(&made), later);
                assert_eq!(json_of(again.unwrap())["changes"], first["changes"]);
            }
            assert_eq!(database.operation_revision().unwrap(), revision);
        } else {
            // A moment before its end it still counts.
            let signup = serde_json::from_value(json!({
                "answer": "maybe", "starts_at": START,
            }))
            .unwrap();
            let before = database.sign_up(&cy, id(&made), signup, end - 1);
            assert_eq!(code(before), "ok");
            let refused = database.cancel_operation(&owner, id(&made), end);
            assert_eq!(code(refused), "operation_over");
        }
        let signup = serde_json::from_value(json!({
            "answer": "no", "starts_at": START,
        }))
        .unwrap();
        let refused = database.sign_up(&bo, id(&made), signup, now);
        assert_eq!(code(refused), "operation_over");
        for (by, whose) in [(&bo, &bo), (&cy, &cy), (&owner, &bo)] {
            let refused = database.remove_signup(by, id(&made), whose, now);
            assert_eq!(code(refused), "operation_over");
        }
        let edit = serde_json::from_value(form(&made)).unwrap();
        let refused = database.edit_operation(&owner, id(&made), edit, now);
        assert_eq!(code(refused), "operation_over");
    }
    // Cancelled ones stay with the coming ones until their planned end.
    let list = |database: &mut Database, now| {
        let list = serde_json::to_value(database.operations(&owner, now).unwrap()).unwrap();
        ["upcoming", "past"].map(|which| list[which].as_array().unwrap().len())
    };
    assert_eq!(list(&mut database, START + 2 * HOUR - 1), [2, 0]);
    assert_eq!(list(&mut database, START + 2 * HOUR), [0, 2]);
}

#[test]
fn what_is_sent_is_checked() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner] = members(&mut database);
    let role = || ("A", None);
    let long = "é".repeat(2001);
    let roles: Vec<_> = (0..13)
        .map(|n| json!({ "name": format!("r{n}") }))
        .collect();
    let mut number = 0;
    let mut with = |field: &str, value: Value, now: u64| {
        number += 1;
        let mut plan = plan(START, &[role()]);
        plan["key"] = json!(format!("k{number}"));
        plan[field] = value;
        let new = serde_json::from_value(plan).unwrap();
        code(database.create_operation(&owner, new, now))
    };
    for (field, value) in [
        ("title", json!(" \u{200b} ")),
        ("title", json!("a".repeat(101))),
        ("description", json!(long)),
        ("place", json!("a".repeat(101))),
        ("minutes", json!(14)),
        ("minutes", json!(1441)),
        ("roles", json!([])),
        ("roles", json!(roles)),
        ("roles", json!([{ "name": "" }])),
        ("roles", json!([{ "name": "a".repeat(41) }])),
        (
            "roles",
            json!([{ "name": "Gunner" }, { "name": " gunner " }]),
        ),
        ("roles", json!([{ "name": "A", "places": 0 }])),
        ("roles", json!([{ "name": "A", "places": 101 }])),
        ("starts_at", json!(NOW - 5 * MINUTE - 1)),
        ("starts_at", json!(NOW + 366 * DAY + 1)),
        ("starts_at", json!(u64::MAX >> 1)),
    ] {
        assert_eq!(
            with(field, value.clone(), NOW),
            "bad_request",
            "{field} {value}"
        );
    }
    for (field, value) in [
        ("title", json!("a".repeat(100))),
        ("description", json!("é".repeat(2000))),
        ("minutes", json!(15)),
        ("minutes", json!(1440)),
        ("roles", json!(roles[..12])),
        ("roles", json!([{ "name": "a".repeat(40), "places": 100 }])),
        ("starts_at", json!(NOW - 5 * MINUTE)),
        ("starts_at", json!(NOW + 366 * DAY)),
    ] {
        assert_eq!(with(field, value.clone(), NOW), "ok", "{field} {value}");
    }

    // Text is kept as others will see it.
    let mut messy = plan(START, &[(" Gun\u{202e}ners ", Some(2))]);
    messy["title"] = json!(" Night\n\u{200b}run ");
    messy["description"] = json!("\n Bring\ta ship\r\n\r\nand\u{2028}snacks\u{0} \n");
    messy["place"] = json!(" \u{3164} ");
    let made = database.create_operation(&owner, new("messy", messy), NOW);
    let made = json_of(made.unwrap().0);
    assert_eq!(made["title"], "Night run");
    assert_eq!(made["description"], "Bring a ship\n\nand\nsnacks");
    assert_eq!(made["place"], Value::Null);
    assert_eq!(made["roles"][0]["name"], "Gunners");
    for ship in [json!("a".repeat(81)), json!("a".repeat(80))] {
        let fits = ship.as_str().unwrap().len() == 80;
        let signup = json!({ "answer": "maybe", "ship": ship });
        let answer = say(&mut database, &owner, &made, signup);
        assert_eq!(code(answer), if fits { "ok" } else { "bad_request" });
    }

    // One that has started keeps its start through an edit.
    let mut form = form(&made);
    form["title"] = json!("Started");
    let edit = serde_json::from_value(form.clone()).unwrap();
    let running = START + HOUR;
    let after = database.edit_operation(&owner, id(&made), edit, running);
    assert_eq!(code(after), "ok");
    // Moving it into the past is something else.
    form["version"] = json!(2);
    form["starts_at"] = json!(START + MINUTE);
    let edit = serde_json::from_value(form).unwrap();
    let refused = database.edit_operation(&owner, id(&made), edit, running);
    assert_eq!(code(refused), "bad_request");
}

#[test]
fn each_member_has_twenty_operations_and_all_together_a_hundred() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let planners: [String; 6] = members(&mut database);
    let owner = &planners[0];
    for planner in &planners[1..] {
        database.give_rank(owner, planner, "officer", NOW).unwrap();
    }
    let try_make = |database: &mut Database, by: &str, key: &str, now: u64| {
        let new = new(key, plan(START, &[("A", None)]));
        database.create_operation(by, new, now)
    };
    let mut first = None;
    for (number, planner) in planners[..5].iter().enumerate() {
        for own in 0..20u64 {
            // Long enough apart for the allowance.
            let now = NOW + own * MINUTE;
            let made = try_make(&mut database, planner, &format!("k{own}"), now);
            let made = json_of(made.unwrap().0);
            if number == 0 && own == 0 {
                first = Some(made);
            }
        }
    }
    let first = first.unwrap();
    let later = NOW + HOUR;
    let refused = try_make(&mut database, owner, "more", later);
    let is = |limit: &str, result: &Result<(Operation, bool), Problem>| matches!(result, Err(Problem::NotAllowed(told)) if told.contains(limit));
    assert!(is("You already have 20", &refused), "{refused:?}");
    assert!(is("remove it", &refused), "{refused:?}");
    let refused = try_make(&mut database, &planners[5], "more", later);
    assert!(is("can be removed", &refused), "{refused:?}");
    assert!(is("already has 100", &refused), "{refused:?}");
    // Asking for one of them again is no new one.
    let (again, is_new) = try_make(&mut database, owner, "k0", later).unwrap();
    assert_eq!(
        (json_of(again)["id"].clone(), is_new),
        (first["id"].clone(), false)
    );

    // A cancelled one still counts until it would be over.
    database.cancel_operation(owner, id(&first), later).unwrap();
    let refused = try_make(&mut database, owner, "more", later);
    assert!(is("You already have 20", &refused), "{refused:?}");
    // Removing it frees its place at once, in both limits.
    database.delete_operation(owner, id(&first), later).unwrap();
    assert_eq!(code(try_make(&mut database, owner, "more", later)), "ok");
    let refused = try_make(&mut database, &planners[5], "more", later);
    assert!(is("already has 100", &refused), "{refused:?}");
    // One that is over no longer counts anyway.
    let after = START + 2 * HOUR;
    let new = new("later", plan(after + HOUR, &[("A", None)]));
    assert_eq!(code(database.create_operation(owner, new, after)), "ok");
}

#[test]
fn only_what_is_cancelled_or_over_can_be_removed() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, officer, member] = members(&mut database);
    database
        .give_rank(&owner, &officer, "officer", NOW)
        .unwrap();
    let cancelled = make(&mut database, &officer, "c", &[("Gunners", None)]);
    let over = make(&mut database, &officer, "o", &[("Gunners", None)]);
    let other = make(&mut database, &owner, "x", &[("Gunners", None)]);
    for operation in [&cancelled, &over, &other] {
        going(&mut database, &member, operation, 0);
    }
    let end = START + 2 * HOUR;
    let refused = database.delete_operation(&owner, id(&over), end - 1);
    assert_eq!(code(refused), "operation_open");
    database
        .cancel_operation(&officer, id(&cancelled), NOW)
        .unwrap();
    // Neither by who merely signed up, nor by who has lost the permission and
    // didn't create it.
    database.give_rank(&owner, &officer, "member", NOW).unwrap();
    for (by, operation) in [(&member, &cancelled), (&officer, &other)] {
        let refused = database.delete_operation(by, id(operation), end);
        assert_eq!(code(refused), "not_allowed");
    }
    let revision = database.operation_revision().unwrap();
    // The creator without the permission, and who may manage all.
    database
        .delete_operation(&officer, id(&cancelled), NOW)
        .unwrap();
    database.delete_operation(&owner, id(&over), end).unwrap();
    assert_eq!(database.operation_revision().unwrap(), revision + 2);
    for operation in [&cancelled, &over] {
        let gone = database.operation(&owner, id(operation), NOW);
        assert_eq!(code(gone), "not_found");
        let again = database.delete_operation(&owner, id(operation), end);
        assert_eq!(code(again), "not_found");
    }
    for table in ["operation_roles", "operation_signups"] {
        let query = format!("SELECT count(*) FROM {table}");
        assert_eq!(column::<u32>(&database, &query), [1], "{table}");
    }
    let logged: Vec<String> = column(
        &database,
        "SELECT detail ->> 'title' FROM activity WHERE kind = 'operation_deleted'",
    );
    assert_eq!(logged, ["Salvage night"; 2]);
    // Nothing is left of it, so the same key makes a new one.
    database
        .give_rank(&owner, &officer, "officer", NOW)
        .unwrap();
    let again = make(&mut database, &officer, "c", &[("Gunners", None)]);
    assert_ne!(again["id"], cancelled["id"]);
}

#[test]
fn whoever_could_give_officer_before_the_update_still_can() {
    let all = r#"["invite","remove_members","assign_ranks","view_log","manage_hauls"]"#;
    let fewer = r#"["invite","remove_members","assign_ranks","view_log"]"#;
    for (change, granted) in [
        // As it was made.
        ("", &["captain", "officer"][..]),
        (
            "UPDATE ranks SET name = 'Quartermaster' WHERE id = 'officer'",
            &["captain", "officer"],
        ),
        // All ranks allow what this one does, but not all can give it.
        (
            "UPDATE ranks SET permissions = '[]' WHERE id = 'officer'",
            &["captain", "major", "officer"],
        ),
        // Nothing to give any more.
        ("DELETE FROM ranks WHERE id = 'officer'", &[]),
    ] {
        let folder = Folder::new();
        let mut old = open_version(&folder, 7);
        let [owner, captain, member] = members(&mut old);
        // From the top: one that can't give ranks, one above that lacks something, one above that allows
        // all of it, Officer, and one below that does too.
        old.connection
            .execute_batch(&format!(
                "UPDATE ranks SET position = 2 WHERE id = 'officer';
                 INSERT INTO ranks VALUES ('herald', 'Herald', '[\"invite\"]', 5),
                     ('major', 'Major', '{fewer}', 4),
                     ('captain', 'Captain', '{all}', 3), ('cadet', 'Cadet', '{all}', 1);
                 UPDATE accounts SET rank = 'captain' WHERE id = '{captain}';
                 {change};"
            ))
            .unwrap();
        drop(old);

        let mut database = open(&folder);
        let found: Vec<String> = column(
            &database,
            "SELECT id FROM ranks WHERE permissions LIKE '%manage_operations%' ORDER BY id",
        );
        assert_eq!(found, granted, "{change}");
        if !granted.is_empty() {
            let given = database.give_rank(&captain, &member, "officer", NOW);
            assert_eq!(code(given), "ok", "{change}");
        }
        assert_eq!(
            database.ranks(&owner).unwrap().len(),
            6 - usize::from(granted.is_empty())
        );
    }
}

#[test]
fn creating_and_changing_too_often_has_to_wait() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, bo] = members(&mut database);
    let mut made = Vec::new();
    for number in 0..10 {
        made.push(make(
            &mut database,
            &owner,
            &format!("k{number}"),
            &[("A", None)],
        ));
    }
    let try_make = |database: &mut Database, key: &str, now| {
        let new = new(key, plan(START, &[("A", None)]));
        database.create_operation(&owner, new, now)
    };
    let refused = try_make(&mut database, "more", NOW);
    assert_eq!(refused.err(), Some(Problem::RateLimited(60)));
    // Asking again for one is free, and changes have an allowance of their own.
    assert!(!try_make(&mut database, "k0", NOW).unwrap().1);
    assert_eq!(code(try_make(&mut database, "more", NOW + MINUTE)), "ok");

    let role = role(&made[0], 0);
    let signup = |number: u32| json!({ "answer": "going", "role": role, "ship": format!("ship {}", number % 2) });
    for number in 0..60 {
        say(&mut database, &bo, &made[0], signup(number)).unwrap();
    }
    let refused = say(&mut database, &bo, &made[0], signup(0));
    assert_eq!(refused, Err(Problem::RateLimited(2)));
    // What changes nothing is free.
    say(&mut database, &bo, &made[0], signup(59)).unwrap();
    // Nor does an account use up another's.
    say(&mut database, &owner, &made[0], signup(0)).unwrap();
    // Hauls have theirs apart.
    let refused = database.remove_signup(&bo, id(&made[0]), &bo, NOW);
    assert_eq!(code(refused), "rate_limited");
    let later = database.remove_signup(&bo, id(&made[0]), &bo, NOW + 2 * SECOND);
    assert_eq!(code(later), "ok");
}

#[test]
fn the_log_keeps_what_was_planned_changed_and_taken_from_others() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner, bo] = members(&mut database);
    let made = make(&mut database, &owner, "a", &[("A", None)]);
    going(&mut database, &owner, &made, 0);
    going(&mut database, &bo, &made, 0);
    let mut changed = form(&made);
    changed["title"] = json!("Mining night");
    edit(&mut database, &owner, &made, changed).unwrap();
    // Neither one's own nor what isn't there is written down.
    for account in [&owner, "nobody"] {
        database
            .remove_signup(&owner, id(&made), account, NOW)
            .unwrap();
    }
    database.remove_signup(&owner, id(&made), &bo, NOW).unwrap();
    database.cancel_operation(&owner, id(&made), NOW).unwrap();
    let log = database.activity(&owner, None).unwrap();
    let log = serde_json::to_value(log).unwrap();
    let entries = log["entries"].as_array().unwrap().iter().rev();
    let entries: Vec<_> = entries
        .filter(|it| {
            it["kind"].as_str().unwrap().contains("operation") || it["kind"] == "signup_removed"
        })
        .map(|it| json!([it["kind"], it["actor"], it["subject"], it["detail"]]))
        .collect();
    let was = json!({ "title": "Salvage night" });
    let is = json!({ "title": "Mining night" });
    assert_eq!(
        entries,
        [
            json!(["operation_created", "player0", null, was]),
            json!(["operation_changed", "player0", null, is]),
            json!(["signup_removed", "player0", "player1", is]),
            json!(["operation_cancelled", "player0", null, is]),
        ]
    );
}

#[test]
fn nothing_points_to_whoever_is_gone() {
    for how in ["deleted", "removed"] {
        let folder = Folder::new();
        let mut database = open(&folder);
        let [owner, gone, bo] = members(&mut database);
        database.give_rank(&owner, &gone, "officer", NOW).unwrap();
        let theirs = make(&mut database, &gone, "a", &[("Gunners", Some(1))]);
        let other = make(&mut database, &owner, "b", &[("Gunners", Some(1))]);
        let untouched = make(&mut database, &owner, "c", &[("Gunners", None)]);
        going(&mut database, &gone, &other, 0);
        going(&mut database, &bo, &other, 0);
        back_up_daily(&folder.0, NOW).unwrap();
        let backup = backups(&folder)[0].clone();
        let revision = database.operation_revision().unwrap();
        match how {
            "deleted" => database.delete_own_account(&gone, NOW).unwrap(),
            _ => remove(&mut database, &gone),
        }
        assert_eq!(
            database.operation_revision().unwrap(),
            revision + 1,
            "{how}"
        );

        let check = |database: &mut Database| {
            let after = seen(database, &bo, &other);
            // Whoever was next moves up.
            assert_eq!(line(&after), expect(&[(&bo, 0)]));
            assert_eq!(after["changes"], 4);
            let after = seen(database, &bo, &theirs);
            assert_eq!(after["creator"], Value::Null);
            assert_eq!(after["title"], "Salvage night");
            assert_eq!(seen(database, &bo, &untouched)["changes"], 1);
            let tables = [
                "SELECT count(*) FROM operations WHERE creator = ?1",
                "SELECT count(*) FROM operation_signups WHERE account = ?1",
            ];
            for query in tables {
                let found: u32 = database
                    .connection
                    .query_row(query, [&gone], |row| row.get(0))
                    .unwrap();
                assert_eq!(found, 0, "{how}: {query}");
            }
        };
        check(&mut database);
        // A backup from before brings them back no more than anything else.
        let reached = database.operation_revision().unwrap();
        drop(database);
        restore(&folder.0, &backup, NOW + SECOND).unwrap();
        let mut database = open(&folder);
        assert!(database.operation_revision().unwrap() > reached);
        check(&mut database);
    }
}

#[test]
fn a_database_from_0_11_0_gets_operations() {
    for (change, expected) in [
        ("", &["officer"][..]),
        // The rank above allows all that this one does, but can't give ranks.
        (
            "UPDATE ranks SET name = 'Chief', permissions = '[]' WHERE id = 'officer'",
            &["officer"],
        ),
        ("DELETE FROM ranks WHERE id = 'officer'", &[]),
    ] {
        let folder = Folder::new();
        let mut old = open_version(&folder, 7);
        let [owner, bo] = members(&mut old);
        old.connection.execute_batch(change).unwrap();
        old.connection
            .execute_batch(&format!(
                "INSERT INTO hauls (number, id, poster, posted_at, title, scu, origins,
                     destinations) VALUES (1, 'h', '{bo}', {NOW}, 'Kept', 16, '[]', '[]');
                 INSERT INTO ranks VALUES ('other', 'Officers', '[\"manage_hauls\"]', 7);"
            ))
            .unwrap();
        drop(old);

        let mut database = open(&folder);
        let made = backups(&folder);
        assert_eq!(made, ["community-2026-12-27-120000-before-v8.db"]);
        let granted: Vec<String> = column(
            &database,
            "SELECT id FROM ranks WHERE permissions LIKE '%manage_operations%' ORDER BY id",
        );
        assert_eq!(granted, expected, "{change}");
        let titles: Vec<String> = column(&database, "SELECT title FROM hauls");
        assert_eq!(titles, ["Kept"]);
        let listed = serde_json::to_value(database.operations(&bo, NOW).unwrap()).unwrap();
        assert_eq!(
            (&listed["upcoming"], &listed["past"]),
            (&json!([]), &json!([]))
        );
        assert_eq!(listed["revision"], 1);
        assert_eq!(listed["epoch"].as_str().unwrap().len(), 32);
        make(&mut database, &owner, "a", &[("A", None)]);
        drop(database);

        // The backup from before can be put back, and is updated again.
        restore(&folder.0, &made[0], NOW + SECOND).unwrap();
        let mut database = open(&folder);
        assert_eq!(version(&database.connection).unwrap(), MIGRATIONS.len());
        let listed = serde_json::to_value(database.operations(&bo, NOW).unwrap()).unwrap();
        assert_eq!(listed["upcoming"], json!([]));
        assert!(listed["revision"].as_u64().unwrap() > 2);
    }
}

#[test]
fn a_restore_counts_on_and_starts_a_new_epoch() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner] = members(&mut database);
    make(&mut database, &owner, "a", &[("A", None)]);
    let list = |database: &mut Database| {
        let list = serde_json::to_value(database.operations(&owner, NOW).unwrap()).unwrap();
        (list["epoch"].clone(), list["revision"].as_u64().unwrap())
    };
    let (first, early) = list(&mut database);
    drop(database);
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = backups(&folder)[0].clone();
    // Neither a restart nor tidying with nothing to do counts or starts anew.
    let mut database = open(&folder);
    database.tidy(NOW).unwrap();
    assert_eq!(list(&mut database), (first.clone(), early));
    for key in ["b", "c"] {
        make(&mut database, &owner, key, &[("A", None)]);
    }
    let reached = list(&mut database).1;
    drop(database);

    restore(&folder.0, &backup, NOW + SECOND).unwrap();
    let mut database = open(&folder);
    let (epoch, revision) = list(&mut database);
    assert_eq!(revision, reached + 1);
    assert_ne!(epoch, first);
    drop(database);
    // Also when what was reached can't be read any more.
    fs::write(folder.0.join(DATABASE), "nonsense ".repeat(1000)).unwrap();
    restore(&folder.0, &backup, NOW + 2 * SECOND).unwrap();
    let mut database = open(&folder);
    assert!(list(&mut database).1 > reached + 1_000);
}

/// Operations of `creator` that ended at these times, named by their numbers.
fn ended(database: &Database, prefix: &str, creator: Option<&str>, many: u32, last: u64) {
    database
        .connection
        .execute(
            "WITH RECURSIVE number (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number LIMIT ?3)
             INSERT INTO operations (id, creator, title, starts_at, minutes, ends_at)
             SELECT ?1 || n, ?2, 'Old', ?4 + n - ?3 - 900000, 15, ?4 + n - ?3 FROM number",
            params![prefix, creator, many, last],
        )
        .unwrap();
}

#[test]
fn past_ones_are_deleted_after_ninety_days_or_when_there_are_too_many() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner] = members(&mut database);
    let old = make(&mut database, &owner, "a", &[("Gunners", None)]);
    going(&mut database, &owner, &old, 0);
    let end = START + 2 * HOUR;
    let count = |database: &Database, what: &str| {
        column::<u32>(database, &format!("SELECT count(*) FROM {what}"))[0]
    };
    let revision = database.operation_revision().unwrap();
    database.tidy(end + 90 * DAY - 1).unwrap();
    assert_eq!(count(&database, "operations"), 1);
    assert_eq!(database.operation_revision().unwrap(), revision);
    database.tidy(end + 90 * DAY).unwrap();
    for table in ["operations", "operation_roles", "operation_signups"] {
        assert_eq!(count(&database, table), 0, "{table}");
    }
    assert_eq!(database.operation_revision().unwrap(), revision + 1);

    // A creator keeps 50, and those without one 100, however recent others are.
    ended(&database, "theirs", Some(&owner), 60, NOW - HOUR);
    ended(&database, "nobodys", None, 110, NOW);
    database.tidy(NOW).unwrap();
    assert_eq!(count(&database, "operations"), 150);
    assert_eq!(count(&database, "operations WHERE id = 'theirs10'"), 0);
    assert_eq!(count(&database, "operations WHERE id = 'theirs11'"), 1);
    assert_eq!(count(&database, "operations WHERE id = 'nobodys11'"), 1);
    let listed = serde_json::to_value(database.operations(&owner, NOW).unwrap()).unwrap();
    let past = listed["past"].as_array().unwrap();
    assert_eq!(past.len(), 50);
    assert_eq!(past[0]["id"], "nobodys110");
}

/// As many operations as can be coming, each with 500 who signed up.
#[test]
fn full_lists_are_counted_right() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [owner] = members(&mut database);
    database
        .connection
        .execute_batch(&format!(
            "WITH RECURSIVE n (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM n LIMIT 499)
             INSERT INTO accounts (id, discord_id, name, role, joined_at, last_seen_at,
                 seen_before, rank)
             SELECT 'm' || n, '8' || n, 'member ' || n, 'member', {NOW}, 0, 0, 'member' FROM n;
             WITH RECURSIVE n (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM n LIMIT 100)
             INSERT INTO operations (number, id, title, starts_at, minutes, ends_at)
             SELECT n, 'o' || n, 'Full', {START}, 60, {START} + 3600000 FROM n;
             INSERT INTO operation_roles (id, operation, position, name, places)
             SELECT 'a' || number, number, 0, 'A', 100 FROM operations;
             INSERT INTO operation_roles (id, operation, position, name, places)
             SELECT 'b' || number, number, 1, 'B', NULL FROM operations;
             INSERT INTO operation_signups
                 (operation, account, answer, role, signed_for, joined)
             SELECT number, accounts.id,
                 CASE accounts.rowid % 4 WHEN 0 THEN 'no' WHEN 1 THEN 'maybe' ELSE 'going' END,
                 CASE accounts.rowid % 4 WHEN 2 THEN 'a' || number WHEN 3 THEN 'b' || number END,
                 {START}, accounts.rowid
             FROM operations, accounts;"
        ))
        .unwrap();
    let last = "m497";
    let list = serde_json::to_value(database.operations(last, NOW).unwrap()).unwrap();
    let upcoming = list["upcoming"].as_array().unwrap();
    assert_eq!(upcoming.len(), 100);
    for operation in upcoming {
        let going = [0, 1].map(|at| operation["roles"][at]["going"].as_u64().unwrap());
        assert_eq!(
            (going, operation["maybe"].as_u64()),
            ([125, 125], Some(125))
        );
        // The 125th of 100 places.
        assert_eq!(operation["mine"]["reserve"], 25);
    }
    let one = json_of(database.operation(&owner, "o7", NOW).unwrap());
    let signups = one["signups"].as_array().unwrap();
    assert_eq!(signups.len(), 500);
    let reserve = signups.iter().filter(|it| !it["reserve"].is_null());
    assert_eq!(reserve.count(), 25);
}
