//! Feedback reports on their way through the server to a stand-in for GitHub,
//! which itself refuses to be written to while it is public.

use std::collections::BTreeMap;

use base64ct::{Base64, Encoding};
use tokio::time::sleep;

use super::*;
use crate::{
    discord::Player,
    fake_github::{Act, Fail, FakeGitHub, REPOSITORY, TOKEN},
};

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n a picture";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0 a picture";

/// The changes that a report with a picture takes.
const CHANGES: usize = 3;

struct Desk {
    community: Community,
    github: FakeGitHub,
    owner: String,
}

fn picture(kind: &str, bytes: &[u8]) -> Value {
    json!({ "type": format!("image/{kind}"), "data": Base64::encode_string(bytes) })
}

fn report(id: &str) -> Value {
    json!({
        "format": 1, "id": id, "kind": "mission", "what": "The station is wrong",
        "expected": null,
        "app": { "version": "0.12.0", "system": "linux", "device": "computer", "browser": "x" },
        "screen": "plan", "ship": null, "fingerprint": "mission/a/station",
        "mission": { "stops": [1, 2] }, "plan": null, "errors": [], "log": null, "from": null,
    })
}

fn id(number: u32) -> String {
    format!("report-{number:010}")
}

impl Desk {
    /// With a repository that has been looked at.
    async fn open() -> Self {
        let desk = Self::closed().await;
        desk.look_after().await;
        assert!(desk.is_ready().await);
        desk.github.take_acts();
        desk
    }

    async fn closed() -> Self {
        let github = FakeGitHub::start().await;
        let repository = Self::repository(&github);
        let community = Community::set_up_with("Test", "on", "off", Some(repository)).await;
        let (owner, _) = community.owner().await;
        Self {
            community,
            github,
            owner,
        }
    }

    fn repository(github: &FakeGitHub) -> Repository {
        let repository = Repository::new(REPOSITORY.into(), TOKEN).ok().unwrap();
        repository.replaced_by(&github.url).ok().unwrap()
    }

    /// Stop the server and start it again, with so much time for a report.
    async fn restart(&mut self, patience: Duration) {
        self.start_again(patience);
        self.look_after().await;
    }

    fn start_again(&mut self, patience: Duration) {
        let skipped = self.community.app.skipped.load(Ordering::Relaxed);
        let config = |setting: &str| {
            let value = match setting {
                "PUBLIC_URL" => PUBLIC_URL,
                "DISCORD_CLIENT_ID" => CLIENT_ID,
                "DISCORD_CLIENT_SECRET" => CLIENT_SECRET,
                _ => return None,
            };
            Some(value.to_owned())
        };
        let mut config = Config::read(&config).unwrap_or_else(|problem| panic!("{problem}"));
        config.feedback = Some(Self::repository(&self.github));
        let database = Database::open(&self.community.folder.0, unix_time()).unwrap();
        let mut app = App::new(config, database);
        app.feedback = app.feedback.map(|it| it.with_patience(patience));
        app.skipped = skipped.into();
        self.community.app = Arc::new(app);
    }

    /// As if this one had just been opened. There are few ports for more desks.
    async fn start_over(&mut self) {
        self.start_over_closed().await;
        self.look_after().await;
        assert!(self.is_ready().await);
        self.github.take_acts();
    }

    /// The same, before the repository was looked at.
    async fn start_over_closed(&mut self) {
        self.github.start_over();
        let folder = &self.community.folder.0;
        let connection = rusqlite::Connection::open(folder.join("community.db")).unwrap();
        let clear = "DELETE FROM feedback_reports; DELETE FROM feedback_times;";
        connection.execute_batch(clear).unwrap();
        self.start_again(crate::feedback::PATIENCE);
    }

    async fn look_after(&self) {
        let app = &self.community.app;
        app.feedback().unwrap().look_after(app).await;
    }

    /// Look at the repository again if that is due, but at no stuck report.
    async fn check_only(&self) {
        let app = &self.community.app;
        app.feedback().unwrap().look_at_repository(app).await;
    }

    async fn is_ready(&self) -> bool {
        let status = self.community.send("GET", "/v1/status", &[], None).await;
        status.json()["feedback"].as_bool().unwrap()
    }

    async fn member(&self, number: u32) -> String {
        let link = self.community.new_link(&self.owner, 1).await;
        let member = self.community.sign_in(user(number), Some(&link));
        member.await.0
    }

    async fn send_as(&self, token: &str, report: Value, screenshot: Value) -> Answer {
        let body = json!({ "report": report, "screenshot": screenshot });
        let community = &self.community;
        community
            .api("POST", "/v1/feedback", token, Some(body))
            .await
    }

    async fn send(&self, report: Value, screenshot: Value) -> Answer {
        self.send_as(&self.owner, report, screenshot).await
    }

    /// Send the first report with a picture.
    async fn send_first(&self) -> Answer {
        self.send(report(&id(1)), picture("png", PNG)).await
    }

    /// Check that the first report is there, whole and once.
    #[track_caller]
    fn has_first(&self, screenshot: &str) {
        let files = self.github.files();
        let mut names: Vec<_> = files
            .keys()
            .map(|it| it.rsplit('/').next().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(names, [screenshot, "report.json"]);
        assert_eq!(self.github.issues().len(), 1);
    }
}

#[track_caller]
fn is_sent(answer: &Answer, status: u16, number: u32) {
    assert_eq!(answer.status.as_u16(), status, "{}", answer.text);
    assert_eq!(answer.json(), json!({ "id": id(number) }));
}

/// The files with everything but their names cut off.
fn by_name(files: BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    let mut named = BTreeMap::new();
    for (path, bytes) in files {
        let parts: Vec<_> = path.split('/').collect();
        let [folder, month, _, name] = parts[..] else {
            panic!("{path}");
        };
        assert_eq!((folder, month.len()), ("reports", "2026-12".len()));
        named.insert(name.to_owned(), bytes);
    }
    named
}

#[tokio::test]
async fn a_report_arrives_as_agreed_and_only_once() {
    let desk = Desk::open().await;
    let mut sent = report(&id(1));
    // Others can't be made to look like the one who wrote this.
    sent["from"] = json!("Somebody Else");
    sent["balance"] = json!(123_456);
    is_sent(&desk.send(sent.clone(), picture("png", PNG)).await, 201, 1);

    let files = by_name(desk.github.files());
    assert_eq!(files.len(), 2);
    assert_eq!(files["picture.png"], PNG);
    let kept: Value = serde_json::from_slice(&files["report.json"]).unwrap();
    let mut expected = report(&id(1));
    expected["from"] = json!("player0");
    assert_eq!(kept, expected);

    let issues = desk.github.issues();
    assert_eq!(issues.len(), 1);
    assert_eq!(
        issues[0].title,
        "Mission, from a player: \"The station is wrong\""
    );
    assert_eq!(issues[0].labels, ["mission"]);
    assert!(issues[0].body.contains("| From: player0\n"));
    let paths = desk.github.files();
    for path in paths.keys() {
        let link = format!("](https://github.com/{REPOSITORY}/tree/HEAD/{path})\n");
        assert!(issues[0].body.contains(&link), "{}", issues[0].body);
    }

    // The same again needs nothing from GitHub, also after a restart.
    desk.github.take_acts();
    is_sent(&desk.send(sent.clone(), picture("png", PNG)).await, 200, 1);
    let mut desk = desk;
    desk.restart(crate::feedback::PATIENCE).await;
    desk.github.take_acts();
    is_sent(&desk.send(sent, Value::Null).await, 200, 1);
    assert!(desk.github.take_acts().is_empty());
    assert_eq!(desk.github.files(), paths);

    // Without a picture there is one change less.
    is_sent(&desk.send(report(&id(2)), Value::Null).await, 201, 2);
    let changes = [Act::Look, Act::Write, Act::Look, Act::OpenIssue];
    assert!(desk.github.take_acts().ends_with(&changes));
    assert_eq!(desk.github.issues().len(), 2);
}

#[tokio::test]
async fn only_apps_of_members_send_reports() {
    let desk = Desk::open().await;
    desk.send_as(STATE, report(&id(1)), Value::Null)
        .await
        .is_error(401, "signed_out");
    let link = &desk.community.new_link(&desk.owner, 1).await;
    let entrant = Player {
        id: "90007".into(),
        name: "player7".into(),
    };
    let app = &desk.community.app;
    let (link, now) = (link.clone(), app.now());
    let signed_in = app
        .store()
        .run(move |database| database.sign_in_on_web(&entrant, Some(&link), None, now));
    let cookie = format!("{WEB_COOKIE}={}", signed_in.await.unwrap().0);
    let headers = [
        ("x-star-map-api", "1"),
        ("origin", PUBLIC_URL),
        ("cookie", &cookie),
    ];
    let body = json!({ "report": report(&id(1)), "screenshot": null });
    let community = &desk.community;
    let answer = community.send("POST", "/v1/feedback", &headers, Some(body));
    answer.await.is_error(403, "not_allowed");
    assert!(desk.github.take_acts().is_empty());

    // A server without a repository says so.
    let community = Community::new().await;
    let (owner, _) = community.owner().await;
    let body = json!({ "report": report(&id(1)), "screenshot": null });
    let answer = community.api("POST", "/v1/feedback", &owner, Some(body));
    answer.await.is_error(404, "not_found");
}

#[tokio::test]
async fn what_isnt_a_report_goes_nowhere() {
    let desk = Desk::open().await;
    let mut wrong_id = report(&id(1));
    wrong_id["id"] = json!("../../../../../../x");
    let mut large = report(&id(1));
    large["plan"] = json!({ "a": "b".repeat(2 * 1024 * 1024) });
    let mut nested = report(&id(1));
    nested["plan"] = json!("[".repeat(3000));
    for (report, screenshot) in [
        (json!({}), Value::Null),
        (wrong_id, Value::Null),
        (large, Value::Null),
        (nested, Value::Null),
        (report(&id(1)), picture("png", JPEG)),
        (report(&id(1)), picture("svg+xml", b"<svg/>")),
        (report(&id(1)), json!({ "type": "../x", "data": "" })),
    ] {
        let answer = desk.send(report, screenshot).await;
        answer.is_error(400, "bad_request");
    }
    assert!(desk.github.take_acts().is_empty());
}

#[tokio::test]
async fn nothing_is_sent_unless_the_repository_is_private() {
    let mut desk = Desk::closed().await;
    let fine = json!({
        "private": true, "visibility": "private", "archived": false, "has_issues": true,
        "has_pages": false,
    });
    for (name, value) in [
        ("private", json!(false)),
        // As far as a whole company is concerned.
        ("visibility", json!("internal")),
        ("has_pages", json!(true)),
        ("archived", json!(true)),
        ("has_issues", json!(false)),
    ] {
        desk.start_over_closed().await;
        // Not known yet.
        assert!(!desk.is_ready().await);
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        assert!(desk.github.take_acts().is_empty());

        desk.github.set(name, value.clone());
        desk.look_after().await;
        assert!(!desk.is_ready().await, "{name}");
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        assert_eq!(desk.github.take_acts(), [Act::Look]);

        // It is noticed without a restart when that has changed.
        desk.github.set(name, fine[name].clone());
        desk.look_after().await;
        assert!(desk.github.take_acts().is_empty());
        desk.community.skip(MINUTE);
        desk.look_after().await;
        assert!(desk.is_ready().await, "{name}");

        // And the other way round, before anything is sent.
        desk.github.take_acts();
        desk.github.set(name, value);
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        assert_eq!(desk.github.take_acts(), [Act::Look]);
        assert!(!desk.is_ready().await, "{name}");
    }
}

#[tokio::test]
async fn a_repository_that_becomes_public_in_between_gets_nothing_more() {
    let mut desk = Desk::open().await;
    for after in 1..CHANGES {
        desk.start_over().await;
        desk.github.become_public(after);
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        let count = |act: Act| {
            let acts = desk.github.take_acts();
            acts.iter().filter(|it| **it == act).count()
        };
        assert_eq!(count(Act::Write), after);
        assert!(desk.github.issues().is_empty() && !desk.is_ready().await);
        // Not later either.
        desk.community.skip(HOUR);
        desk.look_after().await;
        assert_eq!(desk.github.take_acts(), [Act::Look]);

        desk.github.set("visibility", json!("private"));
        desk.github.set("private", json!(true));
        desk.community.skip(HOUR);
        desk.look_after().await;
        is_sent(
            &desk.send_first().await,
            if after == 1 { 201 } else { 200 },
            1,
        );
        desk.has_first("picture.png");
    }
}

#[tokio::test]
async fn a_token_that_doesnt_work_is_noticed() {
    let mut desk = Desk::closed().await;
    for (act, status) in [
        (Act::Look, 401),
        (Act::Look, 403),
        (Act::Look, 404),
        (Act::Look, 301),
    ] {
        desk.start_over_closed().await;
        desk.github.fail(act, Fail::Status(status), 1);
        desk.look_after().await;
        assert!(!desk.is_ready().await, "{status}");
    }
    // One that is no longer any good says so at once.
    desk.start_over().await;
    desk.github.fail(Act::Write, Fail::Status(401), 1);
    let answer = desk.send_first().await;
    answer.is_error(503, "feedback_unavailable");
    assert!(!answer.text.contains(TOKEN) && !desk.is_ready().await);
    desk.community.skip(MINUTE);
    desk.look_after().await;
    is_sent(&desk.send_first().await, 201, 1);
    desk.has_first("picture.png");
}

const MISSING: [(Act, u16); 5] = [
    (Act::List, 403),
    (Act::Write, 403),
    (Act::Write, 404),
    (Act::OpenIssue, 403),
    (Act::OpenIssue, 410),
];

#[tokio::test]
async fn one_refusal_stops_reports_for_a_minute_only() {
    let mut desk = Desk::open().await;
    for (act, status) in MISSING {
        desk.start_over().await;
        desk.github.fail(act, Fail::Status(status), 1);
        let answer = desk.send_first().await;
        answer.is_error(503, "feedback_unavailable");
        assert!(!answer.text.contains(TOKEN));
        // Members can still write one meanwhile.
        assert!(desk.is_ready().await, "{act:?} {status}");
        desk.github.take_acts();
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        assert!(desk.github.take_acts().is_empty());
        desk.community.skip(MINUTE);
        let sent = desk.send_first().await;
        assert!(sent.status.is_success(), "{act:?} {status}: {}", sent.text);
        desk.has_first("picture.png");
    }
}

#[tokio::test]
async fn a_permission_that_stays_missing_is_tried_less_and_less() {
    let mut desk = Desk::open().await;
    for (act, status) in MISSING {
        desk.start_over().await;
        desk.github.fail(act, Fail::Status(status), usize::MAX);
        // In minutes, up to three hours.
        for (tries, wait) in [1, 2, 4, 8, 16, 32, 64, 128, 180, 180]
            .into_iter()
            .enumerate()
        {
            desk.send_first()
                .await
                .is_error(503, "feedback_unavailable");
            assert!(desk.github.has_seen(act), "{act:?} {status} {tries}");
            // From the second time on the app is told not to offer it.
            assert_eq!(
                desk.is_ready().await,
                tries == 0,
                "{act:?} {status} {tries}"
            );
            desk.github.take_acts();
            // Almost all of that time nothing is asked at all.
            desk.community.skip(wait * MINUTE - 20 * SECOND);
            desk.look_after().await;
            if tries < 3 {
                let answer = desk.send_first().await;
                answer.is_error(503, "feedback_unavailable");
            }
            assert!(
                desk.github.take_acts().is_empty(),
                "{act:?} {status} {tries}"
            );
            desk.community.skip(20 * SECOND);
            desk.check_only().await;
        }
        // What works again starts anew.
        desk.github.recover();
        desk.send_first().await;
        desk.has_first("picture.png");
        desk.github.fail(act, Fail::Status(status), 1);
        let second = desk.send(report(&id(2)), Value::Null).await;
        second.is_error(503, "feedback_unavailable");
        assert!(desk.is_ready().await, "{act:?} {status}");
    }
}

#[tokio::test]
async fn a_picture_that_is_already_gone_is_no_trouble() {
    let mut desk = Desk::open().await;
    for sent_again in [true, false] {
        desk.start_over().await;
        // The picture arrives, and the report doesn't.
        desk.github.fail_after(Act::Write, Fail::Status(500), 1);
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        desk.github.fail(Act::Delete, Fail::Status(404), 1);
        if sent_again {
            is_sent(&desk.send(report(&id(1)), Value::Null).await, 201, 1);
        } else {
            desk.community.skip(2 * MINUTE);
            desk.look_after().await;
        }
        assert!(desk.github.has_seen(Act::Delete) && desk.is_ready().await);
        // Nothing is left to do.
        desk.github.take_acts();
        desk.community.skip(2 * MINUTE);
        desk.look_after().await;
        assert!(desk.github.take_acts().is_empty());
    }
}

#[tokio::test]
async fn a_report_gets_its_issue_after_its_account_was_deleted() {
    let mut desk = Desk::open().await;
    let members = [desk.member(1).await, desk.member(2).await];
    for (member, has_report) in members.iter().zip([true, false]) {
        desk.start_over().await;
        let mut sent = report(&id(1));
        sent["from"] = json!("me");
        let failing = if has_report {
            (Act::OpenIssue, 0)
        } else {
            (Act::Write, 1)
        };
        desk.github
            .fail_after(failing.0, Fail::Status(500), failing.1);
        let answer = desk.send_as(member, sent, picture("png", PNG)).await;
        answer.is_error(503, "feedback_unavailable");
        let gone = desk.community.api("DELETE", "/v1/me", member, None).await;
        assert!(gone.status.is_success(), "{}", gone.text);
        desk.community.skip(2 * MINUTE);
        desk.look_after().await;
        if has_report {
            desk.has_first("picture.png");
            // They are gone, so their name isn't written down once more.
            assert!(desk.github.issues()[0].body.contains("| From: not told\n"));
        } else {
            assert!(desk.github.files().is_empty() && desk.github.issues().is_empty());
        }
        let folder = &desk.community.folder.0;
        let connection = rusqlite::Connection::open(folder.join("community.db")).unwrap();
        let count = "SELECT count(*) FROM feedback_reports";
        let left: u32 = connection.query_row(count, [], |row| row.get(0)).unwrap();
        assert_eq!(left, 0);
    }
}

#[tokio::test]
async fn whatever_fails_a_report_arrives_once_when_it_is_sent_again() {
    let mut desk = Desk::open().await;
    let fails = [Fail::Status(500), Fail::Status(422), Fail::Lose];
    for act in [Act::Look, Act::List, Act::Write, Act::OpenIssue] {
        // The first, the second or the third time that it is asked for this.
        for (fail, before) in fails
            .iter()
            .flat_map(|fail| [0, 1, 2].map(|it| (*fail, it)))
        {
            let happens = match act {
                Act::Look => true,
                Act::Write => before < 2,
                _ => before == 0,
            };
            if !happens {
                continue;
            }
            desk.start_over().await;
            desk.github.fail_after(act, fail, before);
            let what = format!("{act:?} after {before}");
            desk.send_first()
                .await
                .is_error(503, "feedback_unavailable");
            assert!(desk.is_ready().await, "{what}");
            // Until it is certain that no issue is on its way.
            desk.community.skip(15 * SECOND);
            let answer = desk.send_first().await;
            assert!(answer.status.is_success(), "{what}: {}", answer.text);
            desk.has_first("picture.png");
            is_sent(&desk.send_first().await, 200, 1);
            desk.has_first("picture.png");
        }
    }
}

#[tokio::test]
async fn an_issue_that_may_still_appear_is_waited_for() {
    let desk = Desk::open().await;
    desk.github.fail(Act::OpenIssue, Fail::Status(502), 1);
    desk.send_first()
        .await
        .is_error(503, "feedback_unavailable");
    desk.github.take_acts();
    desk.send_first()
        .await
        .is_error(503, "feedback_unavailable");
    assert!(!desk.github.has_seen(Act::OpenIssue));
    desk.community.skip(15 * SECOND);
    is_sent(&desk.send_first().await, 201, 1);
    desk.has_first("picture.png");
}

#[tokio::test]
async fn an_issue_is_found_among_many() {
    let desk = Desk::open().await;
    desk.github.fail(Act::OpenIssue, Fail::Lose, 1);
    desk.send_first()
        .await
        .is_error(503, "feedback_unavailable");
    // One of them mentions it, and one has no text that is ours.
    desk.github
        .add_issue(&format!("See Report ID: `{}`", id(1)));
    for _ in 0..70 {
        desk.github.add_issue("Something else");
    }
    is_sent(&desk.send_first().await, 200, 1);
    assert_eq!(desk.github.issues().len(), 72);
}

#[tokio::test]
async fn github_that_is_still_busy_with_a_change_is_asked_again() {
    let desk = Desk::open().await;
    desk.github.fail(Act::Write, Fail::Status(409), 2);
    is_sent(&desk.send_first().await, 201, 1);
    desk.has_first("picture.png");
}

#[tokio::test]
async fn a_restart_in_the_middle_leaves_no_report_without_an_issue() {
    let mut desk = Desk::open().await;
    // However far it gets in this time on a slow machine, it must end well.
    for (act, fail) in [
        (Act::Write, Fail::Hang),
        (Act::Write, Fail::DoAndHang),
        (Act::OpenIssue, Fail::Hang),
        (Act::OpenIssue, Fail::DoAndHang),
    ] {
        desk.start_over().await;
        desk.restart(Duration::from_secs(1)).await;
        desk.github.fail(act, fail, 1);
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        desk.github.recover();
        desk.restart(crate::feedback::PATIENCE).await;
        let had_report = by_name(desk.github.files()).contains_key("report.json");
        // Whoever sent it could still do so again.
        assert!(!desk.github.has_seen(Act::Read));
        desk.community.skip(2 * MINUTE);
        desk.look_after().await;
        if had_report {
            desk.has_first("picture.png");
        } else {
            // Nor is a picture left without its report.
            assert!(desk.github.files().is_empty() && desk.github.issues().is_empty());
        }
        // There is nothing more to do.
        desk.github.take_acts();
        desk.community.skip(MINUTE);
        desk.look_after().await;
        assert!(desk.github.take_acts().is_empty());
        let status = if had_report { 200 } else { 201 };
        is_sent(&desk.send_first().await, status, 1);
        desk.has_first("picture.png");
    }
}

#[tokio::test]
async fn a_stuck_report_is_seen_to_less_often_the_longer_it_fails() {
    let desk = Desk::open().await;
    desk.github.fail(Act::OpenIssue, Fail::Status(500), 4);
    desk.send_first()
        .await
        .is_error(503, "feedback_unavailable");
    let mut tries = Vec::new();
    for minute in 1..=20 {
        desk.community.skip(MINUTE);
        desk.github.take_acts();
        desk.look_after().await;
        if desk.github.has_seen(Act::OpenIssue) {
            tries.push(minute);
        }
    }
    assert_eq!(tries, [2, 4, 6, 10]);
    desk.has_first("picture.png");
}

#[tokio::test]
async fn a_report_that_github_refuses_holds_up_no_other() {
    let desk = Desk::open().await;
    // One is refused for good, whatever happens to the others.
    desk.github.refuse_issues(&id(1));
    desk.send_first()
        .await
        .is_error(503, "feedback_unavailable");
    desk.github.fail(Act::OpenIssue, Fail::Status(500), 1);
    let second = desk.send(report(&id(2)), Value::Null).await;
    second.is_error(503, "feedback_unavailable");

    let mut tries = Vec::new();
    for minute in 1..=60 {
        desk.community.skip(MINUTE);
        desk.github.take_acts();
        desk.look_after().await;
        if desk.github.has_seen(Act::OpenIssue) {
            tries.push(minute);
        }
        if minute == 3 {
            let issues = desk.github.issues();
            assert_eq!(issues.len(), 1);
            assert!(issues[0].body.contains(&id(2)));
        }
    }
    // The one that is refused is still tried, but less and less.
    assert_eq!(tries, [2, 3, 4, 6, 8, 12, 20, 36]);
    assert_eq!(desk.github.issues().len(), 1);
}

#[tokio::test]
async fn another_choice_of_picture_replaces_the_first() {
    let mut desk = Desk::open().await;
    for (screenshot, left) in [
        (picture("jpeg", JPEG), vec!["picture.jpg", "report.json"]),
        (Value::Null, vec!["report.json"]),
        (
            picture("png", b"\x89PNG\r\n\x1a\n new"),
            vec!["picture.png", "report.json"],
        ),
    ] {
        desk.start_over().await;
        desk.github.fail(Act::OpenIssue, Fail::Status(500), 1);
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        desk.community.skip(15 * SECOND);
        is_sent(&desk.send(report(&id(1)), screenshot).await, 201, 1);
        let files = by_name(desk.github.files());
        assert_eq!(files.keys().collect::<Vec<_>>(), left);
        assert_ne!(files.get("picture.png").map(|it| &**it), Some(PNG));
        let issue = &desk.github.issues()[0].body;
        assert_eq!(issue.contains("[The picture]"), left.len() == 2);
    }
}

#[tokio::test]
async fn nobody_writes_over_a_report_that_is_there() {
    let desk = Desk::open().await;
    is_sent(&desk.send_first().await, 201, 1);
    let bo = desk.member(1).await;
    let answer = desk.send_as(&bo, report(&id(1)), Value::Null).await;
    answer.is_error(400, "bad_request");
    // Nor if this server has forgotten whose it is.
    let month = desk.github.files().keys().next().unwrap()[8..15].to_owned();
    let path = format!("reports/{month}/{}/report.json", id(2));
    desk.github.put(&path, b"{}");
    let answer = desk.send(report(&id(2)), Value::Null).await;
    answer.is_error(400, "bad_request");
    assert_eq!(desk.github.files()[&path], b"{}");
}

#[tokio::test]
async fn a_restored_backup_sends_nothing_twice() {
    let desk = Desk::open().await;
    is_sent(&desk.send_first().await, 201, 1);
    let folder = &desk.community.folder.0;
    let connection = rusqlite::Connection::open(folder.join("community.db")).unwrap();
    connection
        .execute("DELETE FROM feedback_reports", [])
        .unwrap();
    is_sent(&desk.send_first().await, 200, 1);
    desk.has_first("picture.png");
}

#[tokio::test]
async fn github_is_left_alone_when_it_asks_for_that() {
    let desk = Desk::open().await;
    desk.github.fail(Act::Write, Fail::Busy, 1);
    desk.send_first()
        .await
        .is_error(503, "feedback_unavailable");
    // That says nothing about the repository.
    assert!(desk.is_ready().await);
    desk.github.take_acts();
    desk.community.skip(50 * SECOND);
    for _ in 0..3 {
        desk.send_first()
            .await
            .is_error(503, "feedback_unavailable");
        desk.look_after().await;
    }
    assert!(desk.github.take_acts().is_empty());
    desk.community.skip(10 * SECOND);
    is_sent(&desk.send_first().await, 201, 1);
}

#[tokio::test]
async fn slow_reports_hold_up_nobody_else() {
    let desk = Arc::new(Desk::open().await);
    let mut members = vec![desk.owner.clone()];
    for number in 1..=4 {
        members.push(desk.member(number).await);
    }
    desk.github.fail(Act::Write, Fail::Hang, usize::MAX);
    let mut sending = Vec::new();
    for (number, member) in (1..).zip(&members[..4]) {
        let (sender, member) = (desk.clone(), member.clone());
        sending.push(tokio::spawn(async move {
            let sent = sender.send_as(&member, report(&id(number)), Value::Null);
            sent.await
        }));
        // The same member can't send a second one meanwhile.
        let member = &members[number as usize - 1];
        loop {
            let answer = desk.send_as(member, json!({}), Value::Null).await;
            if answer.status == StatusCode::TOO_MANY_REQUESTS {
                answer.is_error(429, "rate_limited");
                break;
            }
            // Theirs hasn't arrived yet. Trying costs nothing but a try.
            answer.is_error(400, "bad_request");
            sleep(Duration::from_millis(20)).await;
        }
    }
    // There is no room for more in memory.
    let answer = desk.send_as(&members[4], report(&id(5)), Value::Null).await;
    answer.is_error(503, "feedback_unavailable");
    for member in &members {
        let me = desk.community.api("GET", "/v1/me", member, None).await;
        assert_eq!(me.status, StatusCode::OK);
    }
    assert!(desk.is_ready().await);
    for sending in sending {
        assert!(!sending.is_finished());
        sending.abort();
    }
}

#[tokio::test]
async fn a_report_goes_on_without_whoever_sent_it() {
    let desk = Arc::new(Desk::open().await);
    desk.github.fail(Act::List, Fail::Hang, 1);
    let sender = desk.clone();
    let sending = tokio::spawn(async move { sender.send_first().await });
    while !desk.github.has_seen(Act::List) {
        sleep(Duration::from_millis(5)).await;
    }
    sending.abort();
    assert!(sending.await.is_err());
    // Still being worked on.
    let answer = desk.send(json!({}), Value::Null).await;
    answer.is_error(429, "rate_limited");
}

#[tokio::test]
async fn a_report_that_never_comes_whole_isnt_waited_for_long() {
    let desk = Desk::open().await;
    // From here on time only passes while all wait for it.
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let app = desk.community.app.clone();
    let (status, error) = send_endless(app, "1.1.1.1", "POST /v1/feedback", &desk.owner).await;
    assert_eq!((status, error), (408, json!("too_slow")));
    assert_eq!(started.elapsed().as_secs(), 15);
}

#[tokio::test]
async fn trying_too_often_is_refused() {
    let desk = Desk::open().await;
    let mut refused = 0;
    // One comes back every half minute, so not many on a slow machine.
    for _ in 0..40 {
        let answer = desk.send(json!({}), Value::Null).await;
        if answer.status == StatusCode::TOO_MANY_REQUESTS {
            answer.is_error(429, "rate_limited");
            assert!(answer.headers.contains_key("retry-after"));
            refused += 1;
        }
    }
    assert!(refused > 0);
}

#[tokio::test]
async fn a_member_is_told_when_they_can_send_more() {
    let desk = Desk::open().await;
    for number in 1..=10 {
        is_sent(
            &desk.send(report(&id(number)), Value::Null).await,
            201,
            number,
        );
    }
    let answer = desk.send(report(&id(11)), Value::Null).await;
    answer.is_error(429, "rate_limited");
    let wait: u64 = answer.header("retry-after").parse().unwrap();
    assert!((80_000..=86_400).contains(&wait), "{wait}");
    is_sent(&desk.send(report(&id(3)), Value::Null).await, 200, 3);
}
