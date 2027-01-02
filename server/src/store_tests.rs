use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::folder::Folder;

/// 27 December 2026, 12:00 UTC.
const NOW: u64 = 1_798_372_800_000;

fn open(folder: &Folder) -> Database {
    Database::open(&folder.0, NOW).unwrap()
}

fn player(number: u32) -> Player {
    Player {
        id: format!("9000{number}"),
        name: format!("player{number}"),
    }
}

fn owner_id(database: &Database) -> String {
    database.owners().unwrap()[0].0.clone()
}

/// Returns the token and the account.
fn join(database: &mut Database, number: u32) -> (String, Account) {
    let invite = if database.has_owner().unwrap() {
        database.invite(&owner_id(database), 1, 1, NOW).unwrap()
    } else {
        database.owner_invite(NOW).unwrap()
    };
    database
        .sign_in(&player(number), Some(&invite.code), "PC", NOW)
        .unwrap()
}

fn names(database: &Database) -> Vec<String> {
    column(database, "SELECT name FROM accounts ORDER BY name")
}

/// The IDs of the players who are kept out.
fn blocked(database: &Database) -> Vec<String> {
    column(database, "SELECT id FROM blocked ORDER BY name")
}

fn remove(database: &mut Database, id: &str) {
    let owner = owner_id(database);
    database.remove_account(&owner, id, NOW).unwrap();
}

fn let_back_in(database: &mut Database, id: &str) {
    let owner = owner_id(database);
    database.unblock(&owner, id, NOW).unwrap();
}

fn column<T: rusqlite::types::FromSql>(database: &Database, query: &str) -> Vec<T> {
    let mut query = database.connection.prepare(query).unwrap();
    let values = query.query_map([], |row| row.get(0)).unwrap();
    values.collect::<Result<_, _>>().unwrap()
}

fn backups(folder: &Folder) -> Vec<String> {
    backup_names(&folder.0).unwrap()
}

#[test]
fn everything_is_still_there_after_a_restart_and_only_ours_to_read() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (token, account) = join(&mut database, 0);
    back_up_daily(&folder.0, NOW).unwrap();
    drop(database);
    let mut database = open(&folder);
    let found = database.session(&secrets::hash(&token), NOW);
    assert_eq!(found, Ok(account));
    database.check().unwrap();

    let backup = format!("{BACKUPS}/{}", backups(&folder)[0]);
    for file in [DATABASE, "community.db-wal", &backup] {
        let mode = fs::metadata(folder.0.join(file)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600, "{file}");
    }
}

#[test]
fn an_update_backs_up_first_and_happens_whole_or_not_at_all() {
    let folder = Folder::new();
    join(&mut open(&folder), 0);
    assert!(backups(&folder).is_empty());

    let with = |more| [MIGRATIONS, &[more]].concat();
    let bad = "ALTER TABLE accounts ADD COLUMN extra TEXT; NONSENSE;";
    assert!(Database::open_with(&folder.0, NOW, &with(bad)).is_err());
    assert_eq!(names(&open(&folder)), ["player0"]);

    let good = "ALTER TABLE accounts ADD COLUMN extra TEXT;";
    let database = Database::open_with(&folder.0, NOW, &with(good)).unwrap();
    assert_eq!(names(&database), ["player0"]);
    assert_eq!(
        backups(&folder),
        [format!(
            "community-2026-12-27-120000-before-v{}.db",
            MIGRATIONS.len() + 1
        )]
    );
    drop(database);
    Database::open_with(&folder.0, NOW + 1000, &with(good)).unwrap();
    assert_eq!(backups(&folder).len(), 1);

    // This version doesn't know what the newer one stored.
    let refused = Database::open(&folder.0, NOW).err().unwrap();
    assert!(refused.contains("newer version"), "{refused}");
    // The backup from before the update still works with it.
    restore(&folder.0, &backups(&folder)[0], NOW + 2000).unwrap();
    assert_eq!(names(&open(&folder)), ["player0"]);
}

/// A database as version 0.1.0 of the server left it: an owner, two members, an
/// invite and a removed player.
fn first_version(folder: &Folder) -> &'static str {
    let connection = connect(&folder.0.join(DATABASE)).unwrap();
    connection.execute_batch(MIGRATIONS[0]).unwrap();
    connection.pragma_update(None, "user_version", 1).unwrap();
    connection
        .execute_batch(&format!(
            "INSERT INTO accounts VALUES
                 ('a0', '90000', 'player0', 'owner', {NOW}, {day}),
                 ('a1', '90001', 'player1', 'member', {NOW}, {day}),
                 ('a2', '90002', 'player2', 'member', {NOW}, {day});
             INSERT INTO invites VALUES ('i', '0123456789AB', 'member', 5, {NOW} + 1000, 'a0');
             INSERT INTO blocked VALUES ('90003', 'a3', 'player3', {day});",
            day = day(NOW)
        ))
        .unwrap();
    let token = "the token of player0";
    let session = params![secrets::hash(token), "a0", "PC", day(NOW)];
    connection
        .execute("INSERT INTO sessions VALUES (?1, ?2, ?3, ?4)", session)
        .unwrap();
    token
}

#[test]
fn a_community_from_before_there_were_ranks_goes_on() {
    let folder = Folder::new();
    let token = first_version(&folder);
    let mut database = open(&folder);
    let before = backups(&folder);
    let expected = format!(
        "community-2026-12-27-120000-before-v{}.db",
        MIGRATIONS.len()
    );
    assert_eq!(before, [expected]);

    let owner = database.session(&secrets::hash(token), NOW).unwrap();
    assert_eq!(
        (&*owner.id, owner.role, &owner.rank),
        ("a0", Role::Owner, &None)
    );
    let as_cookie = database.web_session(&secrets::hash(token), NOW);
    assert_eq!(as_cookie, Err(Problem::SignedOut));
    assert_eq!(names(&database), ["player0", "player1", "player2"]);
    let ranks: Vec<String> = column(&database, "SELECT DISTINCT rank FROM accounts");
    assert_eq!(ranks, [DEFAULT_RANK]);
    assert_eq!(blocked(&database), ["a3"]);
    assert!(database.activity("a0", None).unwrap().entries.is_empty());
    let mut sign_in = |number| {
        let signed_in = database.sign_in(&player(number), Some("0123456789AB"), "", NOW);
        signed_in.map(|(_, account)| account.permissions.len())
    };
    assert_eq!(sign_in(4), Ok(0));
    assert_eq!(sign_in(3), Err(Problem::Blocked));

    // Its backup can be put back, and is brought up to date like the original.
    database.give_rank("a0", "a1", "officer", NOW).unwrap();
    database.remove_account("a1", "a2", NOW).unwrap();
    drop(database);
    restore(&folder.0, &before[0], NOW + 1000).unwrap();
    let mut database = open(&folder);
    assert_eq!(names(&database), ["player0", "player1"]);
    assert_eq!(blocked(&database), ["a2", "a3"]);
    let refused = database.activity("a1", None).err();
    assert!(matches!(refused, Some(Problem::NotAllowed(_))));
    assert!(database.activity("a0", None).unwrap().entries.is_empty());
    database.give_rank("a0", "a1", "officer", NOW).unwrap();
    let ids: Vec<String> = column(&database, "SELECT id FROM ranks ORDER BY position");
    assert_eq!(ids, ["member", "officer"]);
}

#[test]
fn an_old_log_put_back_forgets_who_left_since() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join(&mut database, 0);
    let [left, forgiven, removed] = [1, 2, 3].map(|number| join(&mut database, number).1.id);
    remove(&mut database, &forgiven);
    let entries = |database: &mut Database| {
        let page = database.activity(&owner.id, None).unwrap();
        let entries = page.entries.into_iter();
        let entries = entries.filter(|entry| entry.kind == "joined" || entry.kind == "removed");
        entries
            .map(|entry| entry.subject.unwrap_or_default())
            .collect::<Vec<_>>()
    };
    let all = ["player2", "player3", "player2", "player1", "player0"];
    assert_eq!(entries(&mut database), all);
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = backups(&folder)[0].clone();

    database.delete_own_account(&left, NOW).unwrap();
    let_back_in(&mut database, &forgiven);
    remove(&mut database, &removed);
    drop(database);
    restore(&folder.0, &backup, NOW + 1000).unwrap();
    let mut database = open(&folder);
    assert_eq!(entries(&mut database), ["", "player3", "", "", "player0"]);
    for gone in [left, forgiven] {
        let query = format!("SELECT id FROM activity WHERE '{gone}' IN (actor, subject)");
        assert!(column::<i64>(&database, &query).is_empty());
    }
}

/// Otherwise an officer could push out of the log what they did before.
#[test]
fn a_member_can_only_add_so_much_to_the_log_in_a_day() {
    const HOUR: u64 = 60 * 60 * 1000;
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join(&mut database, 0);
    let [officer, member, removed, target] =
        [1, 2, 3, 4].map(|number| join(&mut database, number).1.id);
    let (by, member) = (&*officer, &*member);
    database.give_rank(&owner.id, by, "officer", NOW).unwrap();
    database.remove_account(by, &removed, NOW).unwrap();
    let link = database.invite(by, 5, 30, NOW).unwrap();
    // 298 more, spread over the next 298 minutes.
    let minute = |number: u64| NOW + number * 60_000;
    for number in 1..=149 {
        let made = database.invite(by, 1, 1, minute(2 * number - 1)).unwrap();
        let deleted = database.delete_invite(by, &made.id, minute(2 * number));
        deleted.unwrap();
    }

    let full = minute(299);
    let count = |database: &Database| column::<u32>(database, "SELECT count(*) FROM activity")[0];
    let before = count(&database);
    let refused = Problem::RateLimited(60 * 60);
    for (number, result) in [
        database.invite(by, 1, 1, full).map(drop),
        database.delete_invite(by, &link.id, full),
        database.remove_account(by, &target, full),
        database.unblock(by, &removed, full),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(result, Err(refused), "{number}");
    }
    // Nothing of that happened, not even in the list for restored databases.
    assert_eq!(count(&database), before);
    assert_eq!(database.invites(by, full).unwrap().len(), 1);
    assert_eq!(blocked(&database), [&*removed]);
    assert!(names(&database).contains(&"player4".into()));
    let list = fs::read_to_string(folder.0.join(REMOVED)).unwrap();
    assert_eq!(list, format!("{removed} blocked\n"));
    // What changes nothing or isn't there gets its usual answer.
    let same = database.give_rank(by, member, DEFAULT_RANK, full);
    assert_eq!(same, Ok(()));
    let nothing = database.delete_invite(by, "nothing", full);
    assert_eq!(nothing, Err(Problem::NotFound));

    // Others still join with the invite, and that takes up no room.
    let joined = database.sign_in(&player(5), Some(&link.code), "", full);
    joined.unwrap();
    // An owner goes on, and can still read what the officer did.
    for _ in 0..200 {
        let made = database.invite(&owner.id, 1, 1, full).unwrap();
        database.delete_invite(&owner.id, &made.id, full).unwrap();
    }
    database.tidy(full).unwrap();
    let removals = "SELECT actor FROM activity WHERE kind = 'removed'";
    assert_eq!(column::<String>(&database, removals), [by]);

    // The first two entries are from the same moment, and end a day later.
    let day_later = NOW + DAY;
    for (now, wait) in [
        (day_later - 2 * HOUR, 3600),
        (day_later - HOUR / 2, 1800),
        (day_later - 1, 1),
    ] {
        let refused = database.unblock(by, &removed, now);
        assert_eq!(refused, Err(Problem::RateLimited(wait)));
    }
    database.unblock(by, &removed, day_later).unwrap();
    let rank = database.make_rank(&owner.id, "Scout", Permissions::new(), day_later);
    let rank = rank.unwrap().id;
    database
        .order_ranks(&owner.id, &["officer".into(), rank.clone()], day_later)
        .unwrap();
    database.give_rank(by, member, &rank, day_later).unwrap();
    // The next one ends a minute later.
    let refused = database.give_rank(by, member, DEFAULT_RANK, day_later);
    assert_eq!(refused, Err(Problem::RateLimited(60)));
    assert!(database.activity(by, None).is_ok());
    database.delete_own_account(by, day_later).unwrap();
}

/// Also when a request was let through by what somebody could do before.
#[test]
fn every_action_checks_for_itself_who_asks() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join(&mut database, 0);
    let (_, officer) = join(&mut database, 1);
    let (_, member) = join(&mut database, 2);
    let (_, gone) = join(&mut database, 3);
    let (by, id) = (&*officer.id, &*member.id);
    database.give_rank(&owner.id, by, "officer", NOW).unwrap();
    database.give_rank(by, id, DEFAULT_RANK, NOW).unwrap();
    database
        .give_rank(&owner.id, by, DEFAULT_RANK, NOW)
        .unwrap();
    remove(&mut database, &gone.id);

    // Somebody else's, with a part that somebody else has.
    let (haul, part) = hauls::flown_by(&mut database, &owner.id);
    let none = Permissions::new();
    for (by, signed_out) in [(by, false), (&*gone.id, true), ("", true)] {
        for (number, result) in [
            database.invites(by, NOW).map(drop),
            database.invite(by, 1, 1, NOW).map(drop),
            database.delete_invite(by, "", NOW),
            database.remove_account(by, id, NOW),
            database.blocked(by).map(drop),
            database.unblock(by, &gone.id, NOW),
            database.give_rank(by, id, DEFAULT_RANK, NOW),
            database.set_role(by, by, Role::Owner, NOW),
            database.set_role(by, &owner.id, Role::Member, NOW),
            database.make_rank(by, "New", none.clone(), NOW).map(drop),
            database
                .change_rank(by, DEFAULT_RANK, "New", &none, &none, NOW)
                .map(drop),
            database.order_ranks(by, &["officer".into()], NOW),
            database.delete_rank(by, "officer", NOW),
            database.activity(by, None).map(drop),
            database
                .close_haul(by, &haul, Outcome::Cancelled, NOW)
                .map(drop),
            database
                .free_part(by, &haul, &part, None, None, NOW)
                .map(drop),
        ]
        .into_iter()
        .enumerate()
        {
            match result {
                Err(Problem::SignedOut) if signed_out => {}
                Err(Problem::NotAllowed(_)) if !signed_out => {}
                other => panic!("{number} by {by:?}: {other:?}"),
            }
        }
    }
    assert_eq!(names(&database), ["player0", "player1", "player2"]);
}

#[test]
fn whoever_runs_the_server_can_end_an_owner_but_not_the_last() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, lost) = join(&mut database, 0);
    let refused = database.end_owner(&lost.id, NOW);
    assert!(matches!(refused, Err(Problem::NotAllowed(_))));
    let (_, new) = join(&mut database, 1);
    database
        .set_role(&lost.id, &new.id, Role::Owner, NOW)
        .unwrap();
    let link = database.invite(&lost.id, 1, 1, NOW).unwrap();
    let refused = database.remove_account(&new.id, &lost.id, NOW);
    assert!(matches!(refused, Err(Problem::NotAllowed(_))));

    database.end_owner(&lost.id, NOW).unwrap();
    assert_eq!(database.end_owner(&lost.id, NOW), Err(Problem::NotFound));
    assert_eq!(database.owners().unwrap(), [(new.id.clone(), new.name)]);
    let late = database.sign_in(&player(2), Some(&link.code), "", NOW);
    assert_eq!(late.err(), Some(Problem::InviteInvalid));
    database.remove_account(&new.id, &lost.id, NOW).unwrap();
}

#[test]
fn there_is_one_backup_a_day_for_fourteen_days() {
    let folder = Folder::new();
    let mut database = open(&folder);
    fs::create_dir(folder.0.join(BACKUPS)).unwrap();
    fs::write(folder.0.join(BACKUPS).join("unfinished.tmp"), "half").unwrap();
    fs::write(folder.0.join(BACKUPS).join("mine.txt"), "").unwrap();
    for number in 0..20 {
        join(&mut database, number);
        for hour in 0..3 {
            let now = NOW + u64::from(number) * DAY + hour * 60 * 60 * 1000;
            back_up_daily(&folder.0, now).unwrap();
        }
    }
    let kept = backups(&folder);
    assert_eq!(kept.len(), 14);
    assert_eq!(kept[0], "community-2027-01-02-120000.db");
    assert_eq!(kept[13], "community-2027-01-15-120000.db");
    let mut files: Vec<_> = fs::read_dir(folder.0.join(BACKUPS))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files.len(), 15);
    assert_eq!(files[14], "mine.txt");
}

#[test]
fn a_restore_brings_back_accounts_but_not_those_deleted_since() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (token, owner) = join(&mut database, 0);
    let (_, removed) = join(&mut database, 1);
    let (_, left) = join(&mut database, 2);
    join(&mut database, 3);
    let link = database.invite(&owner.id, 5, 30, NOW).unwrap();
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = backups(&folder)[0].clone();

    remove(&mut database, &removed.id);
    database.delete_own_account(&left.id, NOW).unwrap();
    join(&mut database, 4);
    assert_eq!(names(&database).len(), 3);

    let path = folder.0.clone();
    assert!(restore(&path, "../community.db", NOW).is_err());
    assert!(restore(&path, "community-nothing.db", NOW).is_err());
    // Without closing it first, as after a crash: its log is still there.
    std::mem::forget(database);
    let told = restore(&path, &backup, NOW + 1000).unwrap();
    assert!(told.contains("-before-restore.db"), "{told}");

    let mut database = open(&folder);
    let mut accounts = names(&database);
    accounts.sort();
    assert_eq!(accounts, ["player0", "player3"]);
    let session = database.session(&secrets::hash(&token), NOW);
    assert_eq!(session, Err(Problem::SignedOut));
    // Invites ended with the sessions. New ones let in whoever left, but not
    // the player who was removed.
    let mut sign_in = |number, code: &str| {
        let signed_in = database.sign_in(&player(number), Some(code), "", NOW);
        signed_in.map(|(_, account)| account.role)
    };
    assert_eq!(sign_in(2, &link.code), Err(Problem::InviteInvalid));
    assert_eq!(sign_in(1, &link.code), Err(Problem::Blocked));
    assert_eq!(sign_in(0, ""), Ok(Role::Owner));
    let invite = database.invite(&owner.id, 1, 1, NOW).unwrap();
    let back = database.sign_in(&player(2), Some(&invite.code), "", NOW);
    assert_ne!(back.unwrap().1.id, left.id);
    drop(database);

    // The restore itself can be undone.
    let before = backups(&folder)
        .into_iter()
        .find(|name| name.ends_with("-before-restore.db"))
        .unwrap();
    restore(&path, &before, NOW + 2000).unwrap();
    assert!(names(&open(&folder)).contains(&"player4".into()));
}

#[test]
fn a_backup_copied_by_hand_loses_deleted_accounts_too() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let (_, removed) = join(&mut database, 1);
    back_up_daily(&folder.0, NOW).unwrap();
    remove(&mut database, &removed.id);
    drop(database);
    let backup = folder.0.join(BACKUPS).join(&backups(&folder)[0]);
    fs::copy(backup, folder.0.join(DATABASE)).unwrap();
    let mut database = open(&folder);
    assert_eq!(names(&database), ["player0"]);
    let back = database.sign_in(&player(1), None, "", NOW);
    assert_eq!(back.err(), Some(Problem::Blocked));
}

#[test]
fn a_player_who_was_let_back_in_is_not_blocked_again_by_a_restore() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let (_, first) = join(&mut database, 1);
    let (_, second) = join(&mut database, 2);
    // One backup from before the removals, one from between them and the lifting.
    back_up_daily(&folder.0, NOW).unwrap();
    remove(&mut database, &first.id);
    remove(&mut database, &second.id);
    back_up_daily(&folder.0, NOW + DAY).unwrap();
    let owner = owner_id(&database);
    database.unblock(&owner, &first.id, NOW).unwrap();
    let again = database.unblock(&owner, &first.id, NOW);
    assert_eq!(again, Err(Problem::NotFound));
    // The other comes back with an owner's invite from the server itself.
    let invite = database.owner_invite(NOW).unwrap();
    database
        .sign_in(&player(2), Some(&invite.code), "", NOW)
        .unwrap();
    assert!(blocked(&database).is_empty());
    drop(database);

    let made = backups(&folder);
    for backup in &made[..2] {
        restore(&folder.0, backup, NOW + 2 * DAY).unwrap();
        let database = open(&folder);
        assert_eq!(names(&database), ["player0"], "{backup}");
        assert!(blocked(&database).is_empty(), "{backup}");
    }
}

#[test]
fn a_restore_keeps_out_players_the_backup_never_knew() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let (_, early) = join(&mut database, 1);
    let (_, blocked_then) = join(&mut database, 2);
    remove(&mut database, &blocked_then.id);
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = backups(&folder)[0].clone();

    // Removed, let back in, and removed again with another account.
    remove(&mut database, &early.id);
    let_back_in(&mut database, &early.id);
    let (_, early) = join(&mut database, 1);
    remove(&mut database, &early.id);
    let_back_in(&mut database, &blocked_then.id);
    // Unknown to the backup: one is still kept out, the other isn't.
    let (_, late) = join(&mut database, 3);
    remove(&mut database, &late.id);
    let (_, forgiven) = join(&mut database, 4);
    remove(&mut database, &forgiven.id);
    let_back_in(&mut database, &forgiven.id);
    // As after a crash, so that some of this is only in SQLite's log.
    std::mem::forget(database);

    // Twice, because the second one replaces what the first one made.
    for now in [NOW + 1000, NOW + 2000] {
        let told = restore(&folder.0, &backup, now).unwrap();
        assert!(!told.contains("no longer blocked"), "{told}");
        let database = open(&folder);
        assert_eq!(names(&database), ["player0"]);
        let expected = [&early.id, &late.id].map(String::as_str);
        assert_eq!(blocked(&database), expected);
    }
}

#[test]
fn a_damaged_database_is_reported_and_can_be_replaced() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    back_up_daily(&folder.0, NOW).unwrap();
    drop(database);
    let backup = backups(&folder)[0].clone();
    let garbage = "This is not a database. ".repeat(1000);
    fs::write(folder.0.join(DATABASE), &garbage).unwrap();
    assert!(Database::open(&folder.0, NOW).is_err());

    let told = restore(&folder.0, &backup, NOW).unwrap();
    assert!(told.contains("no longer blocked"), "{told}");
    assert!(told.contains("Who appears offline"), "{told}");
    let kept = format!("replaced-{NOW}.db");
    assert!(told.contains(&kept), "{told}");
    assert_eq!(fs::read_to_string(folder.0.join(kept)).unwrap(), garbage);
    assert_eq!(names(&open(&folder)), ["player0"]);

    // A damaged backup changes nothing.
    fs::write(folder.0.join(BACKUPS).join(&backup), &garbage).unwrap();
    assert!(restore(&folder.0, &backup, NOW).is_err());
    assert_eq!(names(&open(&folder)), ["player0"]);
}

#[test]
fn an_account_is_only_deleted_if_that_can_be_remembered() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, account) = join(&mut database, 0);
    fs::create_dir(folder.0.join(REMOVED)).unwrap();
    let deleted = database.delete_own_account(&account.id, NOW);
    assert_eq!(deleted, Err(Problem::Unavailable));
    assert_eq!(names(&database), ["player0"]);
}

#[test]
fn owner_invites_replace_each_other_and_run_out() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let first = database.owner_invite(NOW).unwrap();
    let second = database.owner_invite(NOW).unwrap();
    let mut sign_in = |code: &str, now| {
        let signed_in = database.sign_in(&player(0), Some(code), "", now);
        signed_in.map(|(_, account)| account.role)
    };
    assert_eq!(sign_in(&first.code, NOW), Err(Problem::InviteInvalid));
    let late = NOW + 7 * DAY;
    assert_eq!(sign_in(&second.code, late), Err(Problem::InviteInvalid));
    assert_eq!(sign_in(&second.code, late - 1), Ok(Role::Owner));

    // A member who gets one becomes an owner, who can then replace the first.
    let (_, member) = join(&mut database, 1);
    assert_eq!(member.role, Role::Member);
    let third = database.owner_invite(NOW).unwrap();
    let (_, promoted) = database
        .sign_in(&player(1), Some(&third.code), "", NOW)
        .unwrap();
    assert_eq!((promoted.id, promoted.role), (member.id, Role::Owner));
    let first = database.owners().unwrap()[0].0.clone();
    database.delete_own_account(&first, NOW).unwrap();
}

#[test]
fn tidying_forgets_only_what_has_run_out() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join(&mut database, 0);
    database.invite(&owner.id, 1, 1, NOW).unwrap();
    database.invite(&owner.id, 1, 30, NOW).unwrap();
    let count = |database: &Database, table: &str| {
        let query = format!("SELECT count(*) FROM {table}");
        let count = database.connection.query_row(&query, [], |row| row.get(0));
        count.unwrap()
    };
    database.tidy(NOW + DAY).unwrap();
    let left: (u32, u32) = (count(&database, "sessions"), count(&database, "invites"));
    assert_eq!(left, (1, 1));
    database.tidy(NOW + 91 * DAY).unwrap();
    assert_eq!(count(&database, "sessions"), 0u32);
    assert_eq!(names(&database), ["player0"]);
}

#[test]
fn the_log_ends_after_ninety_days_or_twenty_thousand_entries() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let count = |database: &Database| column::<u32>(database, "SELECT count(*) FROM activity")[0];
    database.tidy(NOW + 90 * DAY - 1).unwrap();
    assert_eq!(count(&database), 2);
    database.tidy(NOW + 90 * DAY).unwrap();
    assert_eq!(count(&database), 0);

    let fill = "WITH RECURSIVE number (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number LIMIT ?1)
                INSERT INTO activity (at, kind, detail) SELECT ?2, 'removed', '{}' FROM number";
    database.connection.execute(fill, [20_007, NOW]).unwrap();
    database.tidy(NOW).unwrap();
    assert_eq!(count(&database), 20_000);
    // The oldest went, and no number is given twice.
    let first: Vec<i64> = column(&database, "SELECT min(id) FROM activity");
    assert_eq!(first, [2 + 7 + 1]);
}

#[test]
fn joining_and_leaving_push_nothing_else_out_of_the_log() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let fill = "WITH RECURSIVE number (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number LIMIT ?1)
                INSERT INTO activity (at, kind, detail) SELECT ?2, ?3, '{}' FROM number";
    for (many, kind) in [(1, "removed"), (6_000, "joined"), (6_000, "left")] {
        let filled = database.connection.execute(fill, params![many, NOW, kind]);
        assert_eq!(filled.unwrap(), many);
    }
    database.tidy(NOW).unwrap();
    let kinds: Vec<String> = column(&database, "SELECT kind FROM activity ORDER BY id");
    assert_eq!(kinds.len(), 5_001);
    assert_eq!(kinds[0], "removed");
}

#[test]
fn a_deleted_account_leaves_no_trace_in_the_files() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let (_, account) = join(&mut database, 77);
    let owner = owner_id(&database);
    // So that the log knows them in both columns.
    let id = &*account.id;
    database.give_rank(&owner, id, "officer", NOW).unwrap();
    database.invite(id, 1, 1, NOW).unwrap();
    let found_in = |files: &[&str], text: &str| {
        files.iter().any(|name| {
            let bytes = fs::read(folder.0.join(name)).unwrap_or_default();
            bytes
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        })
    };
    let database_files = [DATABASE, "community.db-wal"];
    let found = |text: &str| found_in(&[&database_files[..], &[REMOVED]].concat(), text);
    database.tidy(NOW).unwrap();
    assert!(found("900077") && found("player77") && found_in(&database_files, id));
    database.delete_own_account(&account.id, NOW).unwrap();
    database.tidy(NOW).unwrap();
    assert!(!found("900077") && !found("player77") && !found_in(&database_files, id));
}

#[test]
fn only_one_server_uses_a_folder() {
    let folder = Folder::new();
    let lock = Lock::take(&folder.0).unwrap();
    assert!(Lock::take(&folder.0).err().unwrap().contains("Stop it"));
    drop(lock);
    assert!(Lock::take(&folder.0).is_ok());
    let missing = folder.0.join("missing");
    assert!(Lock::take(&missing).err().unwrap().contains("missing"));
}

#[test]
fn invite_codes_are_read_as_people_write_them() {
    let read = |text| read_invite_code(text);
    let code = Some("0123456789AB".to_owned());
    assert_eq!(read("0123456789ab"), code);
    assert_eq!(read(" oi2-345-678-9AB "), code);
    assert_eq!(read("https://a.example/invite/0l23456789ab"), code);
    for wrong in ["", "0123456789a", "0123456789abc", "0123456789au", "é"] {
        assert_eq!(read(wrong), None, "{wrong}");
    }
}

#[test]
fn an_officer_can_remove_few_members_a_day() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join(&mut database, 0);
    let officer = join(&mut database, 1).1.id;
    database
        .give_rank(&owner.id, &officer, "officer", NOW)
        .unwrap();
    let members: Vec<_> = (2..25).map(|n| join(&mut database, n).1.id).collect();
    for member in &members[..20] {
        database.remove_account(&officer, member, NOW).unwrap();
    }
    let refused = database.remove_account(&officer, &members[20], NOW);
    assert_eq!(refused, Err(Problem::RateLimited(60 * 60)));
    assert_eq!(names(&database).len(), 2 + 3);
    // Other things still work, and so does an owner.
    database.invite(&officer, 1, 1, NOW).unwrap();
    database
        .remove_account(&owner.id, &members[20], NOW)
        .unwrap();
    database
        .remove_account(&officer, &members[21], NOW + DAY)
        .unwrap();
}

#[test]
fn only_an_owner_takes_back_what_an_owner_decided() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join(&mut database, 0);
    let [officer, by_owner, by_officer] = [1, 2, 3].map(|n| join(&mut database, n).1.id);
    database
        .give_rank(&owner.id, &officer, "officer", NOW)
        .unwrap();
    database.remove_account(&owner.id, &by_owner, NOW).unwrap();
    database.remove_account(&officer, &by_officer, NOW).unwrap();
    let can = |database: &mut Database, by: &str| -> Vec<usize> {
        let blocked = database.blocked(by).unwrap();
        blocked.iter().map(|player| player.can.len()).collect()
    };
    assert_eq!(can(&mut database, &officer), [0, 1]);
    assert_eq!(can(&mut database, &owner.id), [1, 1]);
    let refused = database.unblock(&officer, &by_owner, NOW);
    assert!(matches!(refused, Err(Problem::NotAllowed(_))));
    assert_eq!(blocked(&database), [&*by_owner, &by_officer]);
    database.unblock(&officer, &by_officer, NOW).unwrap();
    database.unblock(&owner.id, &by_owner, NOW).unwrap();
}

#[test]
fn nobody_gives_a_rank_that_allows_more_than_their_own() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join(&mut database, 0);
    let [captain, member] = [1, 2].map(|n| join(&mut database, n).1.id);
    let mut rank = |name: &str, permissions: &[Permission]| {
        let permissions = permissions.iter().copied().collect();
        let made = database.make_rank(&owner.id, name, permissions, NOW);
        made.unwrap().id
    };
    // Each new one is below those before it.
    let high = rank("Captain", &[Permission::AssignRanks, Permission::Invite]);
    let more = rank("Reader", &[Permission::ViewLog]);
    let less = rank("Scout", &[Permission::Invite]);
    database.give_rank(&owner.id, &captain, &high, NOW).unwrap();
    let ranks = database.ranks(&captain).unwrap();
    let assignable = ranks.iter().filter(|rank| rank.assignable);
    let assignable: Vec<_> = assignable.map(|rank| &*rank.name).collect();
    assert_eq!(assignable, ["Scout", "Member"]);
    let refused = database.give_rank(&captain, &member, &more, NOW);
    assert!(matches!(refused, Err(Problem::NotAllowed(_))));
    database.give_rank(&captain, &member, &less, NOW).unwrap();
}

#[test]
fn nobody_acts_in_anothers_name() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join(&mut database, 0);
    let [officer, victim] = [1, 2].map(|n| join(&mut database, n).1.id);
    database
        .give_rank(&owner.id, &officer, "officer", NOW)
        .unwrap();
    let imitated = Player {
        id: "90001".into(),
        name: "PLAYER0".into(),
    };
    database.sign_in(&imitated, None, "", NOW).unwrap();
    database.remove_account(&officer, &victim, NOW).unwrap();
    let invite = database.invite(&officer, 1, 1, NOW).unwrap();

    let told_apart = format!("PLAYER0 ({})", &officer[..5]);
    let log = database.activity(&owner.id, None).unwrap();
    let removal = log.entries.iter().find(|entry| entry.kind == "removed");
    let removal = removal.unwrap();
    assert_eq!(removal.actor.as_ref(), Some(&told_apart));
    assert_eq!(removal.subject.as_deref(), Some("player2"));
    let shown: Vec<_> = database.accounts(&owner.id, NOW).unwrap();
    let shown: Vec<_> = shown.iter().map(|member| &*member.name).collect();
    let real = format!("player0 ({})", &owner.id[..5]);
    assert_eq!(shown, [&*real, &*told_apart]);
    let invites = database.invites(&owner.id, NOW).unwrap();
    let theirs = invites.iter().find(|other| other.id == invite.id);
    assert_eq!(theirs.unwrap().by.as_ref(), Some(&told_apart));

    // Nor by adding what tells the two apart to a name.
    let faked = Player {
        id: "90001".into(),
        name: format!("player0 ({})", &owner.id[..5]),
    };
    database.sign_in(&faked, None, "", NOW).unwrap();
    let shown = database.accounts(&owner.id, NOW).unwrap();
    let shown: Vec<_> = shown.iter().map(|member| &*member.name).collect();
    let both = format!("{real} ({})", &officer[..5]);
    assert_eq!(shown, [&*real, &*both]);

    // An officer who deletes their account is still missed.
    database.delete_own_account(&officer, NOW).unwrap();
    let log = database.activity(&owner.id, None).unwrap();
    assert_eq!(
        log.entries[0].detail,
        serde_json::json!({ "rank": "Officer" })
    );
    let left = database.accounts(&owner.id, NOW).unwrap();
    assert_eq!(left[0].name, "player0");
}

#[test]
fn backups_let_nobody_in() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (token, _) = join(&mut database, 0);
    let invite = database.owner_invite(NOW).unwrap();
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = folder.0.join(BACKUPS).join(&backups(&folder)[0]);
    let bytes = fs::read(&backup).unwrap();
    let has = |part: &[u8]| bytes.windows(part.len()).any(|found| found == part);
    assert!(has(b"player0"));
    assert!(!has(invite.code.as_bytes()));
    assert!(!has(&secrets::hash(&token)));
    // The database itself still has them.
    assert!(database.session(&secrets::hash(&token), NOW).is_ok());
    assert!(
        database
            .sign_in(&player(1), Some(&invite.code), "", NOW)
            .is_ok()
    );
}

#[path = "store_feedback_tests.rs"]
mod feedback;
#[path = "store_hauls_tests.rs"]
mod hauls;
#[path = "store_operations_tests.rs"]
mod operations;
#[path = "store_private_tests.rs"]
mod private;

/// Whoever joins after an update would otherwise be in no backup until the next
/// day.
#[test]
fn a_backup_from_before_an_update_or_a_restore_isnt_that_days() {
    let folder = Folder::new();
    first_version(&folder);
    let mut database = open(&folder);
    join(&mut database, 1);
    assert_eq!(backups(&folder).len(), 1);
    back_up_daily(&folder.0, NOW + 1000).unwrap();
    let made = backups(&folder);
    assert_eq!(made.len(), 2, "{made:?}");
    assert_eq!(made[1], "community-2026-12-27-120001.db");
    // That one is.
    back_up_daily(&folder.0, NOW + 2000).unwrap();
    assert_eq!(backups(&folder).len(), 2);

    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 1);
    drop(database);
    back_up_daily(&folder.0, NOW - DAY).unwrap();
    restore(&folder.0, &backups(&folder)[0], NOW).unwrap();
    back_up_daily(&folder.0, NOW + 1000).unwrap();
    assert_eq!(backups(&folder).len(), 3, "{:?}", backups(&folder));
}

#[test]
fn a_restore_shows_nobody_who_has_chosen_to_appear_offline() {
    // A backup of today, and one from before there was that choice.
    for since in [MIGRATIONS.len(), CHOICES_SINCE - 1] {
        let folder = Folder::new();
        drop(open_version(&folder, since));
        let connection = connect(&folder.0.join(DATABASE)).unwrap();
        for number in 0..4 {
            let role = if number == 0 { "owner" } else { "member" };
            let account = "INSERT INTO accounts
                     (id, discord_id, name, role, joined_at, last_seen_at, rank)
                 VALUES ('a' || ?1, '9000' || ?1, 'player' || ?1, ?2, 0, 0, 'member')";
            connection.execute(account, params![number, role]).unwrap();
        }
        if since >= CHOICES_SINCE {
            let hide = "UPDATE accounts SET visible = 0 WHERE id = 'a2'";
            connection.execute(hide, []).unwrap();
        }
        drop(connection);
        back_up_daily(&folder.0, NOW).unwrap();
        let backup = backups(&folder)[0].clone();

        let mut database = open(&folder);
        database.set_visible("a1", false).unwrap();
        database.set_visible("a2", true).unwrap();
        database.delete_own_account("a3", NOW).unwrap();
        // Unknown to the backup.
        let (_, late) = join(&mut database, 4);
        database.set_visible(&late.id, false).unwrap();
        // As after a crash, so that some of this is only in SQLite's log.
        std::mem::forget(database);

        // Twice, because the second one replaces what the first one made.
        for now in [NOW + 1000, NOW + 2000] {
            let told = restore(&folder.0, &backup, now).unwrap();
            assert!(!told.contains("appears offline"), "{told}");
        }
        let database = open(&folder);
        assert_eq!(names(&database), ["player0", "player1", "player2"]);
        assert!(!database.is_visible("a1").unwrap(), "from version {since}");
        assert!(database.is_visible("a2").unwrap(), "from version {since}");
    }
}

fn open_version(folder: &Folder, version: usize) -> Database {
    Database::open_with(&folder.0, NOW, &MIGRATIONS[..version]).unwrap()
}

#[test]
fn an_update_changes_no_day_on_which_somebody_was_last_there() {
    let folder = Folder::new();
    let long_ago = day(NOW) - 5 * DAY;
    drop(open_version(&folder, CHOICES_SINCE - 1));
    connect(&folder.0.join(DATABASE))
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO accounts VALUES
                 ('a0', '90000', 'player0', 'owner', 0, {today}, 'member'),
                 ('a1', '90001', 'player1', 'member', 0, {long_ago}, 'member');",
            today = day(NOW)
        ))
        .unwrap();
    let mut database = open(&folder);
    let days = |database: &mut Database, now| {
        let accounts = database.accounts("a0", now).unwrap();
        [0, 1].map(|at| accounts[at].last_seen_at.unwrap())
    };
    assert_eq!(days(&mut database, NOW), [day(NOW), long_ago]);
    // On several devices, which each have a session of their own.
    for _ in 0..2 {
        database.sign_in(&player(1), None, "PC", NOW).unwrap();
        assert_eq!(days(&mut database, NOW), [day(NOW), long_ago]);
    }
    assert_eq!(days(&mut database, NOW + DAY), [day(NOW); 2]);
}
