//! Private accounts in the database: updates from older versions, backups and
//! what is restored from them.

use rusqlite::types::Value;

use super::*;

const LINK: &str = "0123456789AB";

fn newcomer(name: &str) -> Entrant {
    Entrant::New {
        username: name.into(),
        hash: format!("the hash of {name}"),
    }
}

/// Returns the token and the account.
fn join_as(database: &mut Database, name: &str) -> (String, Account) {
    let invite = if database.has_owner().unwrap() {
        database.invite(&owner_id(database), 1, 1, NOW).unwrap()
    } else {
        database.owner_invite(NOW).unwrap()
    };
    database
        .sign_in(newcomer(name), Some(&invite.code), "PC", NOW)
        .unwrap()
}

fn is_free(database: &mut Database, name: &str) -> bool {
    let invite = database.invite(&owner_id(database), 1, 1, NOW).unwrap();
    match database.may_join(Some(&invite.code), name, NOW) {
        Ok(()) => true,
        Err(Problem::UsernameTaken) => false,
        Err(other) => panic!("{other:?}"),
    }
}

fn holds(file: &Path, part: &[u8]) -> bool {
    let bytes = fs::read(file).unwrap_or_default();
    bytes.windows(part.len()).any(|found| found == part)
}

/// A database as version 0.2.0 of the server left it.
fn second_version(folder: &Folder) {
    let connection = connect(&folder.0.join(DATABASE)).unwrap();
    for migration in &MIGRATIONS[..2] {
        connection.execute_batch(migration).unwrap();
    }
    connection.pragma_update(None, "user_version", 2).unwrap();
    let day = day(NOW);
    connection
        .execute_batch(&format!(
            "INSERT INTO accounts VALUES
                 ('a0', '90000', 'player0', 'owner', {NOW}, {day}, 'member'),
                 ('a1', '90001', 'Ada', 'member', {NOW}, {day}, 'officer');
             INSERT INTO invites VALUES ('i', '{LINK}', 'member', 5, {NOW} + 1000, 'a0');
             INSERT INTO blocked VALUES ('90003', 'a3', 'Bob', {day}, 0);"
        ))
        .unwrap();
}

#[test]
fn communities_of_both_older_versions_go_on_and_can_have_private_accounts() {
    for old in [1, 2] {
        let folder = Folder::new();
        if old == 1 {
            first_version(&folder);
        } else {
            second_version(&folder);
        }
        let mut database = open(&folder);
        let before = backups(&folder);
        assert_eq!(before.len(), 1, "{before:?}");
        // Whoever was removed is still out, and names from Discord are free.
        let refused = database.sign_in(&player(3), Some(LINK), "", NOW);
        assert_eq!(refused.err(), Some(Problem::Blocked));
        database.sign_in(&player(1), None, "", NOW).unwrap();
        for name in ["Ada", "Bob"] {
            let joined = database.sign_in(newcomer(name), Some(LINK), "", NOW);
            assert!(joined.unwrap().1.private);
        }
        let bob = database.login_of("bob").unwrap().unwrap();
        database.make_reset("a0", &bob.account, NOW).unwrap();
        remove(&mut database, &bob.account);
        drop(database);

        // The backup from before there were any can be put back.
        restore(&folder.0, &before[0], NOW + 1000).unwrap();
        let mut database = open(&folder);
        assert!(database.login_of("ada").unwrap().is_none());
        assert!(is_free(&mut database, "Ada"));
        assert!(!is_free(&mut database, "Bob"));
    }
}

#[test]
fn a_community_of_version_2_or_3_goes_on_with_everything_it_had() {
    for old in [2, 3] {
        let folder = Folder::new();
        second_version(&folder);
        let token = secrets::hash("a key");
        let mut before = Vec::new();
        {
            // What the server of that version would do with it.
            let database = Database::open_with(&folder.0, NOW, &MIGRATIONS[..old]).unwrap();
            let connection = &database.connection;
            let session = "INSERT INTO sessions (token_hash, account, device, last_used_at)
                           VALUES (?1, 'a1', 'PC', ?2)";
            connection
                .execute(session, params![token, day(NOW)])
                .unwrap();
            if old == 3 {
                connection
                    .execute_batch(&format!(
                        "INSERT INTO accounts VALUES
                             ('a4', 'private:a4', 'Cy-3', 'member', {NOW}, {NOW}, 'member');
                         INSERT INTO passwords VALUES ('a4', 'cy-3', 'the hash of Cy');"
                    ))
                    .unwrap();
                let link = "INSERT INTO password_resets VALUES (?1, 'a4', 'a0', ?2)";
                connection
                    .execute(link, params![secrets::hash(LINK), NOW + DAY])
                    .unwrap();
                before.push(LINK);
            }
        }
        let rows = |connection: &Connection, table: &str, columns: usize| {
            let mut query = connection
                .prepare(&format!("SELECT * FROM {table}"))
                .unwrap();
            let rows = query.query_map([], |row| {
                (0..columns)
                    .map(|at| row.get(at))
                    .collect::<rusqlite::Result<Vec<Value>>>()
            });
            rows.unwrap().map(Result::unwrap).collect::<Vec<_>>()
        };
        let columns = |connection: &Connection, table: &str| {
            let query = connection
                .prepare(&format!("SELECT * FROM {table}"))
                .unwrap();
            query.column_count()
        };
        let connection = connect(&folder.0.join(DATABASE)).unwrap();
        let names = "SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name";
        let tables: Vec<String> = (connection.prepare(names).unwrap())
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .filter(|name: &String| !name.starts_with("sqlite_"))
            .collect();
        let kept: Vec<_> = tables
            .iter()
            .map(|table| {
                let count = columns(&connection, table);
                (table, count, rows(&connection, table, count))
            })
            .collect();
        drop(connection);
        for name in ["accounts", "sessions", "blocked", "invites"] {
            assert!(
                kept.iter()
                    .any(|(table, _, rows)| *table == name && !rows.is_empty())
            );
        }

        let mut database = open(&folder);
        for (table, count, rows_before) in &kept {
            if *table == "ranks" {
                // An officer may do more since. Hauls have a test for that.
                continue;
            }
            assert_eq!(
                &rows(&database.connection, table, *count),
                rows_before,
                "{table}"
            );
        }
        let version: usize = (database.connection)
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len());
        let made = backups(&folder);
        assert!(made.last().unwrap().ends_with("-before-v8.db"), "{made:?}");
        // Everybody is still signed in, and can be seen until they choose not to.
        assert_eq!(database.session(&token, NOW).unwrap().id, "a1");
        assert!(database.is_visible("a1").unwrap());
        database.set_visible("a1", false).unwrap();
        for code in &before {
            assert_eq!(
                database.reset_for(code, NOW).unwrap().hash,
                "the hash of Cy"
            );
        }
        drop(database);
        assert!(!open(&folder).is_visible("a1").unwrap());
        assert_eq!(backups(&folder), made);
    }
}

#[test]
fn backups_have_no_links_for_new_passwords() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join_as(&mut database, "Ada");
    let (_, member) = join_as(&mut database, "Bob");
    let reset = database.make_reset(&owner.id, &member.id, NOW).unwrap();
    let hash = secrets::hash(&reset.code);
    let known = database.remember_browser("bob", "the hash of Bob", None, NOW);
    let known = secrets::hash(&known.unwrap().unwrap());
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = folder.0.join(BACKUPS).join(&backups(&folder)[0]);
    assert!(!holds(&backup, &hash) && !holds(&backup, reset.code.as_bytes()));
    assert!(!holds(&backup, &known));
    assert!(database.knows_browser("bob", &known, NOW).unwrap());
    // Without this, nobody with a password could sign in after a restore.
    assert!(holds(&backup, b"the hash of Bob"));
    // The original has the link, but never as it is.
    assert!(database.reset_for(&reset.code, NOW).is_ok());
    for file in [DATABASE, "community.db-wal"] {
        assert!(!holds(&folder.0.join(file), reset.code.as_bytes()));
    }
    drop(database);

    // Not even one that got into a backup in some other way is restored.
    fs::copy(folder.0.join(DATABASE), &backup).unwrap();
    restore(&folder.0, &backups(&folder)[0], NOW + 1000).unwrap();
    let database = open(&folder);
    let refused = database.reset_for(&reset.code, NOW).err();
    assert_eq!(refused, Some(Problem::ResetInvalid));
    assert!(!database.knows_browser("bob", &known, NOW).unwrap());
    assert_eq!(
        database.login_of("bob").unwrap().unwrap().account,
        member.id
    );
}

#[test]
fn a_restore_doesnt_bring_back_private_accounts_that_are_gone() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join_as(&mut database, "Ada");
    let [left, removed, forgiven] =
        ["Left", "Removed", "Forgiven"].map(|name| join_as(&mut database, name).1.id);
    back_up_daily(&folder.0, NOW).unwrap();
    let backup = backups(&folder)[0].clone();

    database.delete_own_account(&left, NOW).unwrap();
    remove(&mut database, &removed);
    remove(&mut database, &forgiven);
    assert!(!is_free(&mut database, "forgiven"));
    let_back_in(&mut database, &forgiven);
    // The backup never heard of this one.
    let (_, late) = join_as(&mut database, "Late");
    remove(&mut database, &late.id);
    drop(database);

    for now in [NOW + 1000, NOW + 2000] {
        restore(&folder.0, &backup, now).unwrap();
        let mut database = open(&folder);
        assert_eq!(super::names(&database), ["Ada"]);
        let logins: Vec<String> = column(&database, "SELECT username_key FROM passwords");
        assert_eq!(logins, ["ada"]);
        let free = ["Left", "Removed", "Forgiven", "LATE"].map(|name| is_free(&mut database, name));
        assert_eq!(free, [true, false, true, false]);
    }
    // The owner signs in again with the same password.
    let mut database = open(&folder);
    let login = database.login_of("ada").unwrap().unwrap();
    assert_eq!(login.account, owner.id);
    let who = Entrant::Private {
        account: login.account,
        hash: login.hash,
    };
    let (_, back) = database.sign_in(who, None, "", NOW).unwrap();
    assert_eq!((&*back.name, back.role), ("Ada", Role::Owner));
}

#[test]
fn nobody_gets_into_a_private_account_through_discord() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join_as(&mut database, "Ada");
    let key: Vec<String> = column(&database, "SELECT discord_id FROM accounts");
    assert_eq!(key, [format!("private:{}", owner.id)]);
    for id in [&*key[0], "", "private:", "9000x"] {
        let player = Player {
            id: id.into(),
            name: "Eve".into(),
        };
        let refused = database.sign_in(&player, None, "", NOW);
        assert_eq!(refused.err(), Some(Problem::Unavailable), "{id}");
    }
    // Nor with a password that isn't the account's, or an account that isn't.
    for (account, hash) in [(&*owner.id, "another hash"), ("nobody", "the hash of Ada")] {
        let who = Entrant::Private {
            account: account.into(),
            hash: hash.into(),
        };
        let invite = database.owner_invite(NOW).unwrap();
        let refused = database.sign_in(who, Some(&invite.code), "", NOW);
        assert_eq!(refused.err(), Some(Problem::CodeInvalid));
    }
}

#[test]
fn whoever_runs_the_server_can_help_everybody_with_a_password() {
    let folder = Folder::new();
    let mut database = open(&folder);
    let (_, owner) = join_as(&mut database, "Ada");
    let (_, discord) = join(&mut database, 1);
    let first = database.make_any_reset(&owner.id, NOW).unwrap();
    let second = database.make_any_reset("ADA", NOW).unwrap();
    let refused = database.reset_for(&first.code, NOW).err();
    assert_eq!(refused, Some(Problem::ResetInvalid));
    assert_eq!(
        database.reset_for(&second.code, NOW).unwrap().username,
        "Ada"
    );
    let refused = database.make_any_reset(&discord.id, NOW).err();
    assert!(matches!(refused, Some(Problem::NotAllowed(_))));
    let refused = database.make_any_reset("nobody", NOW).err();
    assert_eq!(refused, Some(Problem::NotFound));
    let log = database.activity(&owner.id, None).unwrap().entries;
    assert_eq!(log[0].kind, "password_reset_made");
    assert_eq!(
        (&log[0].actor, log[0].subject.as_deref()),
        (&None, Some("Ada"))
    );

    // One that has run out is forgotten.
    database.tidy(NOW + DAY - 1).unwrap();
    assert_eq!(resets(&database), 1);
    database.tidy(NOW + DAY).unwrap();
    assert_eq!(resets(&database), 0);
}

#[test]
fn a_private_account_leaves_no_trace_in_the_files_either() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join_as(&mut database, "Ada");
    let (_, account) = join_as(&mut database, "Zaphod");
    database.make_any_reset(&account.id, NOW).unwrap();
    let found = |text: &str| {
        let files = [DATABASE, "community.db-wal"].map(|name| folder.0.join(name));
        files.iter().any(|file| holds(file, text.as_bytes()))
    };
    database.tidy(NOW).unwrap();
    assert!(found("Zaphod") && found("zaphod") && found(&account.id));
    database.delete_own_account(&account.id, NOW).unwrap();
    database.tidy(NOW).unwrap();
    assert!(!found("Zaphod") && !found("zaphod") && !found(&account.id));
}

fn resets(database: &Database) -> u32 {
    column(database, "SELECT count(*) FROM password_resets")[0]
}

/// Two owners and a member. Returns their IDs.
fn two_owners(database: &mut Database) -> [String; 3] {
    let [ada, bob, cyd] = ["Ada", "Bob", "Cyd"].map(|name| join_as(database, name).1.id);
    database.set_role(&ada, &bob, Role::Owner, NOW).unwrap();
    [ada, bob, cyd]
}

#[test]
fn a_link_doesnt_outlast_what_let_its_maker_make_it() {
    type End = fn(&mut Database, &str, &str);
    let ends: [End; 4] = [
        |database, _, maker| database.end_owner(maker, NOW).unwrap(),
        |database, _, maker| {
            let by = maker.to_owned();
            database.set_role(&by, maker, Role::Member, NOW).unwrap();
        },
        |database, _, maker| database.delete_own_account(maker, NOW).unwrap(),
        |database, other, maker| {
            database.end_owner(maker, NOW).unwrap();
            database.remove_account(other, maker, NOW).unwrap();
            // Not even if they come back as an owner.
            let_back_in(database, maker);
            let invite = database.owner_invite(NOW).unwrap();
            let who = newcomer("Bob");
            database.sign_in(who, Some(&invite.code), "", NOW).unwrap();
        },
    ];
    for end in ends {
        let folder = Folder::new();
        let mut database = open(&folder);
        let [ada, bob, cyd] = two_owners(&mut database);
        let reset = database.make_reset(&bob, &cyd, NOW).unwrap();
        assert!(database.reset_for(&reset.code, NOW).is_ok());
        end(&mut database, &ada, &bob);
        assert_eq!(resets(&database), 0);
        let refused = database.reset_password(&reset.code, "new".into(), NOW);
        assert_eq!(refused.err(), Some(Problem::ResetInvalid));
        // What the other one or the server makes is not concerned.
        let reset = database.make_reset(&ada, &cyd, NOW).unwrap();
        assert!(database.reset_for(&reset.code, NOW).is_ok());
    }
}

#[test]
fn a_link_for_a_member_never_opens_an_owners_account() {
    for how in ["another owner", "an owner's invite"] {
        let folder = Folder::new();
        let mut database = open(&folder);
        let [ada, _, cyd] = two_owners(&mut database);
        let reset = database.make_reset(&ada, &cyd, NOW).unwrap();
        if how == "another owner" {
            database.set_role(&ada, &cyd, Role::Owner, NOW).unwrap();
        } else {
            let invite = database.owner_invite(NOW).unwrap();
            let who = Entrant::Private {
                account: cyd.clone(),
                hash: "the hash of Cyd".into(),
            };
            database.sign_in(who, Some(&invite.code), "", NOW).unwrap();
        }
        assert_eq!(resets(&database), 0, "{how}");
        let refused = database.reset_password(&reset.code, "new".into(), NOW);
        assert_eq!(refused.err(), Some(Problem::ResetInvalid), "{how}");
        // Nor when they are a member again.
        database.end_owner(&cyd, NOW).unwrap();
        assert!(database.reset_for(&reset.code, NOW).is_err());
        // Whoever runs the server can still help an owner.
        let reset = database.make_any_reset(&ada, NOW).unwrap();
        assert!(
            database
                .reset_password(&reset.code, "new".into(), NOW)
                .is_ok()
        );
    }
}

/// Should a link be left over in spite of that.
#[test]
fn who_is_an_owner_is_looked_at_again_when_a_link_is_used() {
    for change in [
        "UPDATE accounts SET role = 'member' WHERE name = 'Bob'",
        "UPDATE accounts SET role = 'owner' WHERE name = 'Cyd'",
    ] {
        let folder = Folder::new();
        let mut database = open(&folder);
        let [_, bob, cyd] = two_owners(&mut database);
        let reset = database.make_reset(&bob, &cyd, NOW).unwrap();
        database.connection.execute(change, []).unwrap();
        assert!(database.reset_for(&reset.code, NOW).is_err());
        let refused = database.reset_password(&reset.code, "new".into(), NOW);
        assert_eq!(refused.err(), Some(Problem::ResetInvalid), "{change}");
    }
}

#[test]
fn an_account_knows_a_few_browsers_for_a_year() {
    let folder = Folder::new();
    let mut database = open(&folder);
    join_as(&mut database, "Ada");
    join_as(&mut database, "Bob");
    let mut remember = |replaces: Option<Hash>| {
        let secret = database.remember_browser("ada", "the hash of Ada", replaces, NOW);
        secrets::hash(&secret.unwrap().unwrap())
    };
    let mut known: Vec<_> = (0..6).map(|_| remember(None)).collect();
    known.push(remember(Some(known[3])));
    let knows = |database: &Database, name: &str, now| {
        let knows = known
            .iter()
            .map(|secret| database.knows_browser(name, secret, now));
        knows.map(Result::unwrap).collect::<Vec<_>>()
    };
    let expected = [false, true, true, false, true, true, true];
    assert_eq!(knows(&database, "ada", NOW), expected);
    assert_eq!(knows(&database, "bob", NOW), [false; 7]);
    // Not for a password that isn't theirs, nor for nobody.
    for (name, hash) in [("ada", "the hash of Bob"), ("cyd", "the hash of Ada")] {
        let none = database.remember_browser(name, hash, Some(known[6]), NOW);
        assert_eq!(none.unwrap(), None);
    }
    assert_eq!(knows(&database, "ada", NOW), expected);

    let end = day(NOW) + 365 * DAY;
    assert_eq!(knows(&database, "ada", end - 1), expected);
    assert_eq!(knows(&database, "ada", end), [false; 7]);
    let count =
        |database: &Database| column::<u32>(database, "SELECT count(*) FROM known_browsers")[0];
    database.tidy(end - 1).unwrap();
    assert_eq!(count(&database), 5);
    let ada = owner_id(&database);
    let bob = database.login_of("bob").unwrap().unwrap().account;
    database.set_role(&ada, &bob, Role::Owner, NOW).unwrap();
    database.delete_own_account(&ada, NOW).unwrap();
    assert_eq!(count(&database), 0);
}
