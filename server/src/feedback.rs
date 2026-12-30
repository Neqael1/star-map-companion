//! Passes feedback reports from players on to a private repository at GitHub,
//! and keeps nothing of them here.
//!
//! First come the files, the report itself last, and then the issue about them.
//! A report whose files have arrived gets its issue even if nobody asks again,
//! and never a second one. Before each step the database notes how far it is.

mod issue;
mod report;

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{sleep, timeout_at},
};

pub use self::report::{NewFeedback, Picture, Report};
use crate::{
    github::{Repository, Trouble},
    limits::{Buckets, Rate},
    problem::Problem,
    secrets::{self, Hash},
    store::{Database, Entry},
    web::App,
};

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;

/// For a report, from the first byte the server reads of it to the answer.
pub const PATIENCE: Duration = Duration::from_secs(25);
/// Reports in memory at once. Each takes up to four times its 2 MB.
const AT_ONCE: usize = 4;
/// How often an account may try, whatever comes of it.
const TRIES: Rate = Rate {
    burst: 20.0,
    per_second: 1.0 / 30.0,
};
const REMEMBERED: usize = 10_000;

/// How often to look whether the repository is still there and private.
const CHECK_EVERY: u64 = 3 * HOUR;
/// How often to see if there is something to do.
const TICK: Duration = Duration::from_secs(60);
/// After this time nobody is expected to send a stuck report again.
const STUCK: u64 = 2 * MINUTE;
/// GitHub may still be opening an issue for ten seconds after we stopped
/// waiting for it.
const ISSUE_SETTLES: u64 = 15 * SECOND;

pub struct Feedback {
    repository: Repository,
    state: Mutex<State>,
    /// The accounts whose reports are being worked on.
    senders: Arc<Mutex<HashSet<String>>>,
    places: Arc<Semaphore>,
    tries: Mutex<Buckets<Hash>>,
    /// GitHub takes one change to a repository at a time.
    turn: tokio::sync::Mutex<()>,
    patience: Duration,
}

/// When to do something again: later each time that it fails.
struct Next {
    at: u64,
    wait: u64,
}

impl Next {
    const NOW: Self = Self {
        at: 0,
        wait: MINUTE,
    };

    fn after_success(now: u64, every: u64) -> Self {
        Self {
            at: now + every,
            ..Self::NOW
        }
    }

    fn after_failure(&self, now: u64) -> Self {
        Self {
            at: now + self.wait,
            wait: (self.wait * 2).min(CHECK_EVERY),
        }
    }
}

struct State {
    /// Whether the repository was found to be fine, and nothing has said
    /// otherwise since.
    ready: bool,
    /// Until then GitHub is asked nothing at all.
    paused_until: u64,
    check: Next,
    finish: Next,
    /// When GitHub may be asked again after refusing something, as if a
    /// permission were missing. This starts anew when a report arrives.
    refusal: Next,
    /// What was last said in the server's output, so that it is said once.
    told: Option<String>,
}

/// Why a report didn't arrive.
enum Failure {
    /// At GitHub.
    There(Trouble),
    Here(Problem),
}

impl From<Trouble> for Failure {
    fn from(trouble: Trouble) -> Self {
        Self::There(trouble)
    }
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        Self::Here(problem)
    }
}

/// Keeps a second report of the same account out until it is dropped.
struct Sender {
    account: String,
    senders: Arc<Mutex<HashSet<String>>>,
}

impl Drop for Sender {
    fn drop(&mut self) {
        lock(&self.senders).remove(&self.account);
    }
}

/// The right to send one report, to be kept until it is out of memory.
pub struct Place {
    _sender: Sender,
    _place: OwnedSemaphorePermit,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Feedback {
    pub fn new(repository: Repository) -> Self {
        Self {
            repository,
            state: Mutex::new(State {
                ready: false,
                paused_until: 0,
                check: Next::NOW,
                finish: Next::NOW,
                refusal: Next::NOW,
                told: None,
            }),
            senders: Arc::default(),
            places: Arc::new(Semaphore::new(AT_ONCE)),
            tries: Mutex::new(Buckets::new(TRIES, REMEMBERED)),
            turn: tokio::sync::Mutex::default(),
            patience: PATIENCE,
        }
    }

    #[cfg(test)]
    pub fn with_patience(self, patience: Duration) -> Self {
        Self { patience, ..self }
    }

    /// Whether reports can be sent, as far as is known.
    pub fn is_ready(&self) -> bool {
        lock(&self.state).ready
    }

    pub fn tidy(&self) {
        lock(&self.tries).forget_quiet(Instant::now());
    }

    fn hold(&self, account: &str) -> Option<Sender> {
        let is_first = lock(&self.senders).insert(account.to_owned());
        is_first.then(|| Sender {
            account: account.to_owned(),
            senders: self.senders.clone(),
        })
    }

    /// Before anything of a report is read.
    pub fn enter(&self, account: &str) -> Result<Place, Problem> {
        let tried = lock(&self.tries).take(secrets::hash(account), Instant::now());
        tried.map_err(Problem::RateLimited)?;
        let sender = self.hold(account).ok_or(Problem::TooOften(
            "Your last report is still on its way. Wait a moment and try again.",
            5,
        ))?;
        let place = self.places.clone().try_acquire_owned();
        Ok(Place {
            _sender: sender,
            _place: place.map_err(|_| Problem::FeedbackUnavailable)?,
        })
    }

    /// Say something in the server's output, unless that was the last thing said.
    fn tell(&self, problem: String) {
        let mut state = lock(&self.state);
        if state.told.as_ref() != Some(&problem) {
            eprintln!("{problem}");
            state.told = Some(problem);
        }
    }

    /// Draw the consequences of trouble with GitHub.
    fn heed(&self, trouble: Trouble, now: u64) {
        let problem = {
            let mut state = lock(&self.state);
            match trouble {
                Trouble::Unusable(problem) => {
                    state.ready = false;
                    state.check = state.check.after_failure(now);
                    problem
                }
                // Looking at the repository again would find nothing wrong, so
                // only trying shows whether this has passed. Once may be a whim of
                // GitHub's, and is no reason to tell apps that nothing works.
                Trouble::Forbidden(problem) => {
                    let is_first = state.refusal.at == 0;
                    state.refusal = state.refusal.after_failure(now);
                    state.paused_until = state.refusal.at;
                    if !is_first {
                        state.ready = false;
                        state.check.at = state.paused_until;
                    }
                    problem
                }
                Trouble::Busy(seconds) => {
                    state.paused_until = now + seconds * SECOND;
                    "GitHub was asked too much, so feedback reports have to wait.".into()
                }
                Trouble::Passing(problem) => problem,
            }
        };
        self.tell(problem);
    }

    /// The same for a report, for whoever sent it.
    fn refuse(&self, failure: Failure, now: u64) -> Problem {
        match failure {
            Failure::Here(problem) => problem,
            Failure::There(trouble) => {
                self.heed(trouble, now);
                Problem::FeedbackUnavailable
            }
        }
    }

    /// Ask whether the repository is there and private.
    async fn check(&self, now: u64) {
        match self.repository.confirm().await {
            Ok(()) => {
                let mut state = lock(&self.state);
                state.check = Next::after_success(now, CHECK_EVERY);
                if !state.ready || state.told.is_some() {
                    let name = self.repository.name();
                    println!("Feedback reports go to the private repository {name}.");
                }
                state.ready = true;
                state.told = None;
            }
            Err(trouble) => {
                // For all kinds of trouble, not only for what makes it unusable.
                let next = lock(&self.state).check.after_failure(now);
                self.heed(trouble, now);
                let mut state = lock(&self.state);
                state.check.at = next.at.max(state.paused_until);
                state.check.wait = next.wait;
            }
        }
    }

    fn is_due(&self, next: fn(&State) -> &Next, now: u64) -> bool {
        let state = lock(&self.state);
        now >= state.paused_until && now >= next(&state).at
    }

    /// Look at the repository if that is due.
    pub async fn look_at_repository(&self, app: &App) {
        let now = app.now();
        if self.is_due(|state| &state.check, now) {
            self.check(now).await;
        }
    }

    /// Do what is due: look at the repository, and see to stuck reports.
    pub async fn look_after(&self, app: &App) {
        self.look_at_repository(app).await;
        let now = app.now();
        if self.is_ready() && self.is_due(|state| &state.finish, now) {
            let finished = self.finish_stuck(app).await;
            let mut state = lock(&self.state);
            match finished {
                Ok(true) => state.finish = Next::NOW,
                // A report that failed before may only not be due yet.
                Ok(false) => {}
                Err(()) => state.finish = state.finish.after_failure(now),
            }
        }
    }

    /// See to reports that got stuck on their way, up to the first that fails.
    /// That one is the last to be tried next time. Returns whether all is well:
    /// one was finished, or there are none.
    async fn finish_stuck(&self, app: &App) -> Result<bool, ()> {
        let now = app.now();
        let stuck = async |before: u64| {
            let found = app.store();
            let found = found.run(move |database| database.stuck_reports(before));
            found.await.map_err(drop)
        };
        let due = now.saturating_sub(STUCK);
        let mut is_well = stuck(now).await?.is_empty();
        for Entry { id, account, .. } in stuck(due).await? {
            // Whoever sent it is trying again at this moment.
            let sender = account.map(|account| self.hold(&account).ok_or(()));
            let Ok(_sender) = sender.transpose() else {
                continue;
            };
            let deadline = tokio::time::Instant::now() + self.patience;
            let finished = timeout_at(deadline, async {
                let _turn = self.turn.lock().await;
                // They may have done so since, so what was found is old.
                let found = stuck(due).await.map_err(|()| Problem::Unavailable)?;
                match found.iter().find(|entry| entry.id == id) {
                    Some(entry) => {
                        note(app, entry, Database::retry_report).await?;
                        self.finish(app, entry).await
                    }
                    None => Ok(()),
                }
            });
            let finished = finished.await.unwrap_or_else(|_| Err(too_slow()));
            if let Err(failure) = finished {
                self.refuse(failure, app.now());
                return Err(());
            }
            is_well = true;
        }
        Ok(is_well)
    }

    /// Open the issue for a report whose files are there, or else clear up what
    /// there is of them.
    async fn finish(&self, app: &App, entry: &Entry) -> Result<(), Failure> {
        let folder = folder(entry);
        self.repository.confirm().await?;
        let files = self.repository.files(&folder).await?;
        let has_report = files.iter().any(|file| file.name == report::FILE);
        let kept = if has_report {
            let path = format!("{folder}/{}", report::FILE);
            let kept = self.repository.read(&path).await?;
            let kept: Option<Report> = serde_json::from_slice(&kept).ok();
            // Whoever may write there may have changed it.
            kept.and_then(|report| report.checked().ok())
                .filter(|report| report.id == entry.id)
        } else {
            None
        };
        let picture = files.iter().find(|file| report::is_picture(&file.name));
        if let Some(mut kept) = kept {
            if entry.account.is_none() {
                // Whoever deletes their account isn't named once more.
                kept.from = None;
            }
            let picture = picture.map(|file| &*file.name);
            self.open_issue(app, entry, &kept, picture, true).await?;
            return Ok(());
        }
        if !has_report && let Some(picture) = picture {
            let path = format!("{folder}/{}", picture.name);
            self.repository.delete(&path, picture).await?;
        }
        note(app, entry, |database, id, _| database.end_report(id, false)).await?;
        Ok(())
    }

    /// Pass a report on. Returns whether that made something new.
    async fn deliver(
        &self,
        app: &App,
        by: String,
        mut report: Report,
        picture: Option<Picture>,
    ) -> Result<bool, Failure> {
        let now = app.now();
        let (account, id) = (by.clone(), report.id.clone());
        let store = app.store();
        let done = store.run(move |database| database.is_report_done(&account, &id, now));
        if done.await? {
            return Ok(false);
        }
        let is_waiting = || {
            let state = lock(&self.state);
            !state.ready || now < state.paused_until
        };
        if is_waiting() {
            return Err(Problem::FeedbackUnavailable.into());
        }
        let _turn = self.turn.lock().await;
        // Something may have come up while others had their turn.
        if is_waiting() {
            return Err(Problem::FeedbackUnavailable.into());
        }
        // First of all, so that a report that never leaves doesn't count.
        self.repository.confirm().await?;
        let id = report.id.clone();
        let begun = store.run(move |database| database.begin_report(&by, &id, now));
        let (entry, name) = begun.await?;
        // Whatever name was sent, it is that of the account.
        report.from = report.from.map(|_| name);
        let was_there = self.put_files(&entry, &report, picture.as_ref()).await?;
        let picture = picture.map(|picture| picture.name);
        self.open_issue(app, &entry, &report, picture, was_there)
            .await
    }

    /// Make the folder of a report hold its files and no others of the kind.
    /// Returns whether the report itself was there before.
    async fn put_files(
        &self,
        entry: &Entry,
        report: &Report,
        picture: Option<&Picture>,
    ) -> Result<bool, Failure> {
        let folder = folder(entry);
        let files = self.repository.files(&folder).await?;
        let find = |name: &str| files.iter().find(|file| file.name == name);
        let content = report.content();
        let old = find(report::FILE);
        if entry.is_new && old.is_some_and(|old| !content.is(old)) {
            // Somebody else's, or one that was forgotten here long ago.
            return Err(Problem::BadRequest(
                "This report can't be sent. Write it again as a new one.",
            )
            .into());
        }
        // Chosen for an earlier try, but not for this one.
        let is_left_over = |name: &str| {
            report::is_picture(name) && picture.is_none_or(|picture| picture.name != name)
        };
        for file in files.iter().filter(|file| is_left_over(&file.name)) {
            let path = format!("{folder}/{}", file.name);
            self.repository.delete(&path, file).await?;
        }
        let picture = picture.map(|picture| (picture.name, &picture.content));
        for (name, content) in picture.into_iter().chain([(report::FILE, &content)]) {
            let old = find(name);
            if !old.is_some_and(|old| content.is(old)) {
                let path = format!("{folder}/{name}");
                self.repository.write(&path, content, old).await?;
            }
        }
        Ok(old.is_some())
    }

    /// Open the issue about a report unless there is one. Returns whether this
    /// opened it. If the report `was_there`, so may be the issue, even if the
    /// database knows nothing of it, because it is a restored backup.
    async fn open_issue(
        &self,
        app: &App,
        entry: &Entry,
        report: &Report,
        picture: Option<&str>,
        was_there: bool,
    ) -> Result<bool, Failure> {
        let mut is_there = false;
        if was_there || entry.issue_at.is_some() {
            let mark = issue::mark(&entry.id);
            is_there = self.repository.has_issue(&mark, &entry.since).await?;
            let is_recent = |tried: u64| app.now().abs_diff(tried) < ISSUE_SETTLES;
            if !is_there && entry.issue_at.is_some_and(is_recent) {
                return Err(Problem::FeedbackUnavailable.into());
            }
        }
        if !is_there {
            let folder = folder(entry);
            let page = |file: &str| self.repository.page(&format!("{folder}/{file}"));
            let issue = issue::issue(report, picture, page);
            note(app, entry, Database::open_issue_for).await?;
            self.repository
                .open_issue(&issue.title, &issue.body, issue.label)
                .await?;
            // The last step of all, so the token may do everything.
            lock(&self.state).refusal = Next::NOW;
        }
        note(app, entry, |database, id, _| database.end_report(id, true)).await?;
        Ok(!is_there)
    }
}

fn folder(entry: &Entry) -> String {
    format!("reports/{}/{}", entry.month, entry.id)
}

fn too_slow() -> Failure {
    let problem = "GitHub took too long to answer, so feedback reports have to wait.";
    Trouble::Passing(problem.into()).into()
}

/// Write down how far a report is.
async fn note(
    app: &App,
    entry: &Entry,
    work: impl FnOnce(&mut Database, &str, u64) -> Result<(), Problem> + Send + 'static,
) -> Result<(), Problem> {
    let (id, now) = (entry.id.clone(), app.now());
    app.store()
        .run(move |database| work(database, &id, now))
        .await
}

/// Pass a report on before `PATIENCE` after `started` is over. Once begun this
/// goes on even if whoever sent it stops waiting. Returns whether it is new.
pub async fn pass_on(
    app: Arc<App>,
    by: String,
    (report, picture): (Report, Option<Picture>),
    place: Place,
    started: tokio::time::Instant,
) -> Result<bool, Problem> {
    let sending = tokio::spawn(async move {
        let _place = place;
        let feedback = app.feedback().ok_or(Problem::NotFound)?;
        let delivering = feedback.deliver(&app, by, report, picture);
        let delivered = timeout_at(started + feedback.patience, delivering).await;
        delivered
            .unwrap_or_else(|_| Err(too_slow()))
            .map_err(|failure| feedback.refuse(failure, app.now()))
    });
    sending.await.unwrap_or(Err(Problem::Unavailable))
}

/// See for as long as the server runs that reports can go out and arrive.
pub async fn keep(app: Arc<App>) {
    let Some(feedback) = app.feedback() else {
        return;
    };
    loop {
        feedback.look_after(&app).await;
        sleep(TICK).await;
    }
}
