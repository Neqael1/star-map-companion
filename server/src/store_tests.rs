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

/// Returns the token and the account.
fn join(database: &mut Database, number: u32) -> (String, Account) {
    let invite = if database.has_owner().unwrap() {
        let owner = &database.accounts().unwrap()[0].account.id.clone();
        database.invite(owner, 1, 1, NOW).unwrap()
    } else {
        database.owner_invite(NOW).unwrap()
    };
    database
        .sign_in(&player(number), Some(&invite.code), "PC", NOW)
        .unwrap()
}

fn names(database: &Database) -> Vec<String> {
    let accounts = database.accounts().unwrap();
    accounts
        .into_iter()
        .map(|member| member.account.name)
        .collect()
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

    let first = MIGRATIONS[0];
    let bad = "ALTER TABLE accounts ADD COLUMN extra TEXT; NONSENSE;";
    assert!(Database::open_with(&folder.0, NOW, &[first, bad]).is_err());
    assert_eq!(names(&open(&folder)), ["player0"]);

    let good = "ALTER TABLE accounts ADD COLUMN extra TEXT;";
    let database = Database::open_with(&folder.0, NOW, &[first, good]).unwrap();
    assert_eq!(names(&database), ["player0"]);
    assert_eq!(
        backups(&folder),
        ["community-2026-12-27-120000-before-v2.db"]
    );
    drop(database);
    Database::open_with(&folder.0, NOW + 1000, &[first, good]).unwrap();
    assert_eq!(backups(&folder).len(), 1);

    // This version doesn't know what the newer one stored.
    let refused = Database::open(&folder.0, NOW).err().unwrap();
    assert!(refused.contains("newer version"), "{refused}");
    // The backup from before the update still works with it.
    restore(&folder.0, &backups(&folder)[0], NOW + 2000).unwrap();
    assert_eq!(names(&open(&folder)), ["player0"]);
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

    database.remove_account(&removed.id, NOW).unwrap();
    database.delete_own_account(&left).unwrap();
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
    database.remove_account(&removed.id, NOW).unwrap();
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
    database.remove_account(&first.id, NOW).unwrap();
    database.remove_account(&second.id, NOW).unwrap();
    back_up_daily(&folder.0, NOW + DAY).unwrap();
    database.unblock(&first.id).unwrap();
    assert_eq!(database.unblock(&first.id), Err(Problem::NotFound));
    // The other comes back with an owner's invite from the server itself.
    let invite = database.owner_invite(NOW).unwrap();
    database
        .sign_in(&player(2), Some(&invite.code), "", NOW)
        .unwrap();
    assert!(database.blocked().unwrap().is_empty());
    drop(database);

    let made = backups(&folder);
    for backup in &made[..2] {
        restore(&folder.0, backup, NOW + 2 * DAY).unwrap();
        let database = open(&folder);
        assert_eq!(names(&database), ["player0"], "{backup}");
        assert!(database.blocked().unwrap().is_empty(), "{backup}");
    }
}

#[test]
fn a_restore_keeps_out_players_the_backup_never_knew() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let (_, early) = join(&mut database, 1);
    let (_, blocked_then) = join(&mut database, 2);
    database.remove_account(&blocked_then.id, NOW).unwrap();
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = backups(&folder)[0].clone();

    // Removed, let back in, and removed again with another account.
    database.remove_account(&early.id, NOW).unwrap();
    database.unblock(&early.id).unwrap();
    let (_, early) = join(&mut database, 1);
    database.remove_account(&early.id, NOW).unwrap();
    database.unblock(&blocked_then.id).unwrap();
    // Unknown to the backup: one is still kept out, the other isn't.
    let (_, late) = join(&mut database, 3);
    database.remove_account(&late.id, NOW).unwrap();
    let (_, forgiven) = join(&mut database, 4);
    database.remove_account(&forgiven.id, NOW).unwrap();
    database.unblock(&forgiven.id).unwrap();
    // As after a crash, so that some of this is only in SQLite's log.
    std::mem::forget(database);

    // Twice, because the second one replaces what the first one made.
    for now in [NOW + 1000, NOW + 2000] {
        let told = restore(&folder.0, &backup, now).unwrap();
        assert!(!told.contains("no longer blocked"), "{told}");
        let database = open(&folder);
        assert_eq!(names(&database), ["player0"]);
        let mut blocked: Vec<_> = database.blocked().unwrap().into_iter().collect();
        blocked.sort_by(|a, b| a.name.cmp(&b.name));
        let blocked: Vec<_> = blocked.iter().map(|b| (&*b.name, &*b.id)).collect();
        assert_eq!(blocked, [("player1", &*early.id), ("player3", &*late.id)]);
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
    let deleted = database.delete_own_account(&account);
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
    let first = database.accounts().unwrap()[0].account.clone();
    database.delete_own_account(&first).unwrap();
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
fn a_deleted_account_leaves_no_trace_in_the_files() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join(&mut database, 0);
    let (_, account) = join(&mut database, 77);
    let found = |text: &str| {
        [DATABASE, "community.db-wal", REMOVED].iter().any(|name| {
            let bytes = fs::read(folder.0.join(name)).unwrap_or_default();
            bytes
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        })
    };
    database.tidy(NOW).unwrap();
    assert!(found("900077") && found("player77"));
    database.delete_own_account(&account).unwrap();
    database.tidy(NOW).unwrap();
    assert!(!found("900077") && !found("player77"));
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
