//! Feedback reports in the database: limits, deleted accounts and what is stuck.

use super::*;

const MINUTE: u64 = 60 * 1000;

fn id(number: u32) -> String {
    format!("report-{number:010}")
}

/// Whether the report was new, or in how many seconds there is room for it.
fn send(database: &mut Database, by: &str, number: u32, now: u64) -> Result<bool, u64> {
    let looked = database.is_report_done(by, &id(number), now).map(drop);
    match database.begin_report(by, &id(number), now) {
        Ok((entry, _)) => {
            assert_eq!(looked, Ok(()));
            Ok(entry.is_new)
        }
        Err(Problem::TooOften(message, seconds)) => {
            assert_eq!(looked, Err(Problem::TooOften(message, seconds)));
            Err(seconds)
        }
        Err(problem) => panic!("{problem:?}"),
    }
}

#[test]
fn a_member_sends_ten_reports_in_a_day() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [ada, bo] = [0, 1].map(|number| join(&mut database, number).1.id);
    for number in 0..10 {
        let now = NOW + u64::from(number) * MINUTE;
        assert_eq!(send(&mut database, &ada, number, now), Ok(true));
    }
    let later = NOW + 10 * MINUTE;
    assert_eq!(send(&mut database, &ada, 10, later), Err(86_400 - 600));
    // Sending one again doesn't count, nor does it concern anybody else.
    assert_eq!(send(&mut database, &ada, 3, later), Ok(false));
    assert_eq!(send(&mut database, &bo, 11, later), Ok(true));
    // Each makes room again a day after it came.
    assert_eq!(send(&mut database, &ada, 10, NOW + DAY - 1), Err(1));
    assert_eq!(send(&mut database, &ada, 10, NOW + DAY), Ok(true));
    assert_eq!(send(&mut database, &ada, 12, NOW + DAY), Err(60));
}

#[test]
fn new_accounts_dont_make_room_for_more_reports() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    for number in 0..100 {
        if number % 10 == 0 {
            let player = 1 + number / 10;
            join(&mut database, player);
        }
        let query = "SELECT id FROM accounts WHERE role = 'member'";
        let account = column::<String>(&database, query).remove(0);
        assert_eq!(send(&mut database, &account, number, NOW), Ok(true));
        // The others are still on their way when the account goes.
        if number % 2 == 0 {
            database.end_report(&id(number), true).unwrap();
        }
        if number % 10 == 9 {
            database.delete_own_account(&account, NOW).unwrap();
        }
    }
    // Nothing that is left says whose they were, only that there were so many.
    let count = "SELECT count(*) FROM feedback_reports";
    assert_eq!(column::<u32>(&database, count), [50]);
    let count = format!("{count} WHERE account IS NOT NULL");
    assert_eq!(column::<u32>(&database, &count), [0]);
    let owner = owner_id(&database);
    assert_eq!(send(&mut database, &owner, 100, NOW), Err(86_400));
    // Not even a restart or the hourly tidying helps.
    drop(database);
    let mut database = open(&folder);
    database.tidy(NOW + DAY - 1).unwrap();
    assert_eq!(send(&mut database, &owner, 100, NOW + DAY - 1), Err(1));
    database.tidy(NOW + DAY).unwrap();
    assert_eq!(send(&mut database, &owner, 100, NOW + DAY), Ok(true));
}

#[test]
fn a_report_belongs_to_who_sent_it_first() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let [ada, bo] = [0, 1].map(|number| join(&mut database, number).1.id);
    let (entry, name) = database.begin_report(&ada, &id(1), NOW).unwrap();
    assert_eq!((&*name, entry.account.as_deref()), ("player0", Some(&*ada)));
    assert_eq!((&*entry.month, entry.issue_at), ("2026-12", None));
    assert_eq!(entry.since, "2026-12-26T12:00:00Z");
    for theirs in [
        database.is_report_done(&bo, &id(1), NOW).map(drop),
        database.begin_report(&bo, &id(1), NOW).map(drop),
    ] {
        assert!(matches!(theirs, Err(Problem::BadRequest(_))));
    }
    assert!(database.begin_report("nobody", &id(2), NOW).is_err());
}

#[test]
fn a_report_that_got_stuck_is_found_until_it_is_done() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let ada = join(&mut database, 0).1.id;
    let stuck = |database: &Database, before: u64| -> Vec<(String, Option<u64>)> {
        let found = database.stuck_reports(before).unwrap();
        found.into_iter().map(|it| (it.id, it.issue_at)).collect()
    };
    for number in 1..=3 {
        database.begin_report(&ada, &id(number), NOW).unwrap();
    }
    assert!(stuck(&database, NOW - 1).is_empty());
    database.open_issue_for(&id(2), NOW + 1).unwrap();
    database.end_report(&id(1), true).unwrap();
    database.end_report(&id(3), false).unwrap();
    assert_eq!(stuck(&database, NOW), [(id(2), Some(NOW + 1))]);
    let done =
        |database: &Database, number: u32| database.is_report_done(&ada, &id(number), NOW).unwrap();
    assert_eq!(
        [1, 2, 3].map(|it| done(&database, it)),
        [true, false, false]
    );

    // Whoever tries again next month still means the same folder.
    let later = NOW + 10 * DAY;
    for number in [2, 3] {
        let (entry, _) = database.begin_report(&ada, &id(number), later).unwrap();
        assert_eq!((entry.is_new, &*entry.month), (false, "2026-12"));
    }
    assert!(stuck(&database, later - 1).is_empty());
    assert_eq!(stuck(&database, later).len(), 2);

    database.tidy(NOW + 30 * DAY - 1).unwrap();
    assert!(done(&database, 1));
    database.tidy(NOW + 30 * DAY).unwrap();
    assert!(!done(&database, 1));
}

#[test]
fn a_stuck_report_outlives_its_account_without_it() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let ada = join(&mut database, 1).1.id;
    for number in 1..=4 {
        database.begin_report(&ada, &id(number), NOW).unwrap();
    }
    database.end_report(&id(1), true).unwrap();
    database.end_report(&id(2), false).unwrap();
    database.delete_own_account(&ada, NOW).unwrap();
    // Only what is still on its way is left, and nothing says whose it was.
    let stuck = database.stuck_reports(NOW).unwrap();
    let found: Vec<_> = stuck
        .iter()
        .map(|it| (&*it.id, it.account.as_deref()))
        .collect();
    assert_eq!(found, [(&*id(3), None), (&*id(4), None)]);
    let count = |database: &Database| {
        column::<u32>(database, "SELECT count(*) FROM feedback_reports").remove(0)
    };
    assert_eq!(count(&database), 2);
    // Nobody can go on with it.
    let owner = owner_id(&database);
    assert!(database.begin_report(&owner, &id(3), NOW).is_err());
    // It is forgotten as soon as it is done, whatever became of it.
    database.end_report(&id(3), true).unwrap();
    assert_eq!(count(&database), 1);
    database.end_report(&id(4), false).unwrap();
    assert_eq!(count(&database), 0);
    // It counts for nobody else, but for all together.
    for number in 5..=14 {
        assert_eq!(send(&mut database, &owner, number, NOW), Ok(true));
    }
    assert_eq!(
        column::<u32>(&database, "SELECT count(*) FROM feedback_times"),
        [14]
    );
}

#[test]
fn a_community_of_version_5_can_send_reports_after_the_update() {
    let folder = Folder::new();
    let mut old = open_version(&folder, 5);
    let ada = join(&mut old, 0).1.id;
    drop(old);
    let mut database = open(&folder);
    assert_eq!(send(&mut database, &ada, 1, NOW), Ok(true));
    assert_eq!(
        backups(&folder),
        ["community-2026-12-27-120000-before-v7.db"]
    );
}

#[test]
fn only_what_is_agreed_is_remembered_of_a_report() {
    let folder = Folder::new();
    let database = open(&folder);
    let columns = |table: &str| {
        let query = format!("SELECT name FROM pragma_table_info('{table}')");
        column::<String>(&database, &query)
    };
    let expected = ["id", "account", "sent_at", "tried_at", "issue_at", "state"];
    assert_eq!(columns("feedback_reports"), expected);
    assert_eq!(columns("feedback_times"), ["sent_at"]);
}
