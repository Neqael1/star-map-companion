//! Reports about problems and ideas that the player sends to whoever looks
//! after the companion.
//!
//! The app makes a report, the page shows it, and exactly that report is what is
//! sent, saved or opened: it is made once and never changed afterwards. Nothing
//! is ever sent without the player asking for it. What may be in one is decided
//! here and nowhere else, by lists of what is allowed: `plan` for the flight
//! plan, `excerpt` for the game's log, and `words` for what is only text.
//!
//! Reports are kept in memory only. The computer and the paired devices each
//! have their own, so that neither can read what the other has made.
mod excerpt;
mod plan;
mod text;
pub mod words;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};

use crate::{
    ApiError, Catalog, LoggedHaul,
    community::{
        Community, refuse_other_sites,
        reports::{Offer, Refusal},
    },
    game_log::{self, Recent},
    is_hauling_template, map_logged_mission,
    shared_plan::{Plan, SharedPlan},
    telemetry::SHARED_TELEMETRY,
    update::REPOSITORY,
};
use plan::{Cleaner, Logged, contract_of, known_ship};
use text::{cut, length, short, written};
use words::Words;

const FORMAT: u32 = 1;
/// How many reports are kept for the computer, and how many for paired devices.
/// Every change that the player makes to one is a new one.
const KEPT: usize = 8;
/// The server takes 2 MB with the picture, which needs up to 1.4 MB of that.
const REPORT_BYTES: usize = 580_000;
/// A plan can have 1 MB, of which little gets into a report.
const DRAFT_LIMIT: usize = 1_200 * 1024;
const SEND_LIMIT: usize = 2 * 1024 * 1024;
const PICTURE_BYTES: usize = 1024 * 1024;
const WHAT: usize = 4_000;
const EXPECTED: usize = 2_000;
const ERRORS: usize = 20;
const ERROR: usize = 500;
/// GitHub refuses longer addresses.
const URL: usize = 7_500;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Mission,
    Cargo,
    Route,
    Community,
    Other,
    Idea,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Mission => "Mission or station",
            Self::Cargo => "Cargo",
            Self::Route => "Route",
            Self::Community => "Community",
            Self::Other => "Something else",
            Self::Idea => "Idea",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct App {
    version: &'static str,
    system: &'static str,
    device: &'static str,
    browser: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Problem {
    at: u64,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Excerpt {
    contract: String,
    lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Report {
    format: u32,
    id: String,
    kind: Kind,
    what: String,
    expected: Option<String>,
    app: App,
    screen: Option<String>,
    ship: Option<String>,
    fingerprint: Option<String>,
    mission: Option<Value>,
    plan: Option<Value>,
    errors: Vec<Problem>,
    log: Option<Excerpt>,
    from: Option<String>,
}

/// A report as it was shown to the player.
struct Draft {
    report: Report,
    /// For which account it may be sent, if a community takes it or might.
    account: Option<String>,
    /// Whether the community was known to take it.
    is_offered: bool,
    /// Held while it is sent. True once the server has it.
    sent: AsyncMutex<bool>,
}

type Drafts = Mutex<VecDeque<Arc<Draft>>>;

/// Who asks: the page on this computer, or one on a paired device.
#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Computer,
    Paired,
}

struct Shared {
    catalog: Arc<Catalog>,
    plan: SharedPlan,
    community: Community,
    log: Box<dyn Fn() -> Option<Recent> + Send + Sync>,
    /// What this computer calls whoever uses it.
    users: Vec<String>,
    computer: Drafts,
    paired: Drafts,
}

#[derive(Clone)]
pub struct Feedback(Arc<Shared>);

/// Reading the log takes a processor core and up to 40 MB for a moment, so only
/// two reports are made at once, however many a paired device asks for.
static MAKING: Semaphore = Semaphore::const_new(2);

impl Feedback {
    pub fn new(catalog: Arc<Catalog>, plan: &SharedPlan, community: &Community) -> Self {
        Self::with(catalog, plan, community, || game_log::read_recent().ok())
    }

    /// With another log than that of the game, for tests.
    pub fn with(
        catalog: Arc<Catalog>,
        plan: &SharedPlan,
        community: &Community,
        log: impl Fn() -> Option<Recent> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Shared {
            catalog,
            plan: plan.clone(),
            community: community.clone(),
            log: Box::new(log),
            users: users(),
            computer: Mutex::default(),
            paired: Mutex::default(),
        }))
    }

    /// The same for both sides, but neither gets at what the other has made.
    pub fn routes<S: Clone + Send + Sync + 'static>(&self, side: Side) -> Router<S> {
        Router::new()
            .route(
                "/api/feedback/draft",
                post(make_draft).layer(DefaultBodyLimit::max(DRAFT_LIMIT)),
            )
            .route(
                "/api/feedback/send",
                post(send_draft).layer(DefaultBodyLimit::max(SEND_LIMIT)),
            )
            .route("/api/feedback/{id}/file", get(save_draft))
            .route("/api/feedback/{id}/public", get(open_draft))
            .layer(Extension(Desk {
                feedback: self.clone(),
                side,
            }))
            .layer(middleware::from_fn(refuse_other_sites))
    }
}

/// The names of the account on this computer: its own, and that of its folder.
fn users() -> Vec<String> {
    let names = ["USERNAME", "USER", "LOGNAME"].map(std::env::var_os);
    let homes = ["USERPROFILE", "HOME"].map(std::env::var_os);
    let homes = homes.into_iter().flatten().map(PathBuf::from);
    let homes = homes.filter_map(|home| home.file_name().map(ToOwned::to_owned));
    let names = names.into_iter().flatten().chain(homes);
    names.filter_map(|name| name.into_string().ok()).collect()
}

/// What the requests of one side work with.
#[derive(Clone)]
struct Desk {
    feedback: Feedback,
    side: Side,
}

impl Desk {
    fn drafts(&self) -> &Drafts {
        match self.side {
            Side::Computer => &self.feedback.0.computer,
            Side::Paired => &self.feedback.0.paired,
        }
    }

    fn keep(&self, draft: Draft) {
        let mut drafts = self.drafts().lock().unwrap_or_else(PoisonError::into_inner);
        if drafts.len() >= KEPT {
            drafts.pop_front();
        }
        drafts.push_back(Arc::new(draft));
    }

    fn find(&self, id: &str) -> Result<Arc<Draft>, ApiError> {
        let drafts = self.drafts().lock().unwrap_or_else(PoisonError::into_inner);
        let found = drafts.iter().find(|draft| draft.report.id == id);
        found.cloned().ok_or_else(|| {
            refuse(
                StatusCode::NOT_FOUND,
                "draft_gone",
                "The app doesn't have this report any more. Look at it again, then try once more.",
            )
        })
    }
}

fn refuse(status: StatusCode, code: &str, message: &str) -> ApiError {
    (status, Json(json!({"error": message, "code": code})))
}

fn invalid(code: &str, message: &str) -> ApiError {
    refuse(StatusCode::UNPROCESSABLE_ENTITY, code, message)
}

/// The page shows every refusal, so also those that come before anything is read.
fn unreadable(rejection: JsonRejection) -> ApiError {
    match rejection.status() {
        status @ StatusCode::PAYLOAD_TOO_LARGE => refuse(
            status,
            "too_large",
            "This is too big for a report. Use a smaller picture, or leave out the plan.",
        ),
        status => refuse(
            status,
            "bad_request",
            "The companion didn't understand this report.",
        ),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct With {
    plan: bool,
    log: bool,
    errors: bool,
    from: bool,
}

#[derive(Deserialize)]
struct Request {
    kind: Kind,
    what: String,
    #[serde(default)]
    expected: Option<String>,
    #[serde(default)]
    screen: Option<String>,
    #[serde(default)]
    ship: Option<String>,
    #[serde(default)]
    browser: Option<String>,
    #[serde(default)]
    errors: Vec<Value>,
    #[serde(default)]
    plan: Option<Plan>,
    #[serde(default)]
    mission: Option<String>,
    #[serde(default)]
    with: With,
}

const TOO_LONG: &str = "This text is too long for a report. Make it shorter, or send it as two.";

impl Request {
    fn texts(&self, words: &Words) -> Result<(String, Option<String>), ApiError> {
        let what = words.clean_own(&written(&self.what));
        let expected = self.expected.as_deref().unwrap_or_default();
        let expected = words.clean_own(&written(expected));
        if what.is_empty() {
            return Err(invalid("empty", "Write what happened first."));
        }
        if length(&what) > WHAT || length(&expected) > EXPECTED {
            return Err(invalid("too_long", TOO_LONG));
        }
        Ok((what, Some(expected).filter(|text| !text.is_empty())))
    }

    fn problems(&self, words: &Words) -> Vec<Problem> {
        if !self.with.errors {
            return Vec::new();
        }
        let first = self.errors.len().saturating_sub(ERRORS);
        let problems = self.errors[first..].iter().filter_map(|error| {
            let at = error["at"].as_f64().filter(|at| (0.0..9e15).contains(at))?;
            // Cut only afterwards, as half a name can't be recognized.
            let text = written(cut(error["text"].as_str()?, 8 * ERROR));
            let text = words.clean_error(&text);
            let text = cut(text.trim(), ERROR).to_owned();
            let at = at as u64;
            (!text.is_empty()).then_some(Problem { at, text })
        });
        problems.collect()
    }
}

/// What a haul in the log leaves open, in a few words.
fn missing(haul: &LoggedHaul) -> String {
    let mut missing = Vec::new();
    for (role, stops) in [("pickup", &haul.pickups), ("delivery", &haul.deliveries)] {
        if stops.is_empty() {
            missing.push(format!("no-{role}"));
        }
        for (at, stop) in stops.iter().enumerate().take(12) {
            if stop.location.is_none() {
                let open = if stop.options.is_empty() {
                    "unknown"
                } else {
                    "choice"
                };
                missing.push(format!("{role}-{}-{open}", at + 1));
            }
        }
    }
    if missing.is_empty() {
        "nothing".into()
    } else {
        missing.join("+")
    }
}

/// The same for everybody who has the same problem with the same kind of
/// contract. Only made from what the game says about that kind of contract.
fn fingerprint(kind: Kind, haul: Option<&LoggedHaul>, mission: Option<&Value>) -> Option<String> {
    let kind = json!(kind);
    let kind = kind.as_str()?;
    let tracked = mission.filter(|_| SHARED_TELEMETRY);
    let tracked = tracked.and_then(|it| it["telemetry"]["definition"].as_str());
    let definition = haul.map(|haul| &*haul.definition);
    let definition = definition.filter(|it| !it.is_empty()).or(tracked)?;
    let known = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    if definition.len() > 80 || !definition.bytes().all(known) {
        return None;
    }
    let missing = haul.map_or_else(|| "not-in-log".into(), missing);
    let definition = definition.to_ascii_lowercase();
    Some(cut(&format!("{kind}/{definition}/{missing}"), 200).to_owned())
}

const SYSTEM: &str = if cfg!(windows) {
    "windows"
} else if cfg!(target_os = "macos") {
    "macos"
} else if cfg!(target_os = "linux") {
    "linux"
} else {
    "other"
};

impl Shared {
    /// Whether a paired device is shown this contract anyway, as a mission of the
    /// plan on this computer or as a haul to import. What the device itself says
    /// about its plan proves nothing.
    fn is_shown(&self, recent: &Recent, id: &str) -> bool {
        let plan = self.plan.plan().unwrap_or_default();
        let is_open = || {
            let open = game_log::parse_lines_with(recent.text.lines(), false);
            let mut open = open.iter();
            open.any(|it| it.id == id && is_hauling_template(&it.template))
        };
        plan::has_contract(&plan, id) || is_open()
    }

    /// What the log says of the contracts in `plan` that were tracked, to tell it
    /// from what only telemetry says. For a paired device it is as with `is_shown`.
    fn logged(&self, side: Side, recent: &Recent, plan: &Plan) -> HashMap<String, Logged> {
        let mut found = HashMap::new();
        let mut wanted = plan::tracked_contracts(plan);
        let own = self.plan.plan().unwrap_or_default();
        for has_ended in [false, true] {
            if SHARED_TELEMETRY || wanted.is_empty() {
                break;
            }
            for logged in game_log::parse_lines_with(recent.text.lines(), has_ended) {
                let is_open = !has_ended && is_hauling_template(&logged.template);
                let is_shown = is_open || plan::has_contract(&own, &logged.id);
                if wanted.contains(&*logged.id) && (side == Side::Computer || is_shown) {
                    wanted.remove(&*logged.id);
                    let id = logged.id.clone();
                    let haul = map_logged_mission(&self.catalog, logged);
                    found.insert(id, haul.into());
                }
            }
        }
        found
    }

    /// Put a report together. Blocks while the game's log is read.
    fn make(
        &self,
        side: Side,
        request: &Request,
        player: Option<String>,
    ) -> Result<(Report, Vec<&'static str>), ApiError> {
        let mut words = Words::default();
        words.add_community(self.community.private_words());
        words.add_system(self.users.iter().cloned());
        let (what, expected) = request.texts(&words)?;
        let recent = (self.log)().unwrap_or_default();
        words.read(&recent.start);
        words.read(&recent.text);
        words.add_places(self.catalog.locations.iter().map(|place| &*place.name));

        // A page that couldn't load its map has no plan to send along.
        let plan = request.plan.clone().or_else(|| self.plan.plan());
        let plan = plan.unwrap_or_default();
        let asked = request.mission.as_deref().filter(|id| !id.is_empty());
        let found = asked.and_then(|id| plan::find(&plan, id));
        let logged = self.logged(side, &recent, &plan);
        let mut cleaner = Cleaner::new(&self.catalog, &words, &plan, &logged);
        let mission = found.map(|(mission, is_theirs)| cleaner.mission(mission, is_theirs));
        // One that isn't in the plan may still be in the log.
        let contract = match found {
            Some((mission, _)) => contract_of(mission),
            None => asked,
        };
        let contract = contract.filter(|id| side == Side::Computer || self.is_shown(&recent, id));
        let logged = contract.and_then(|id| game_log::read_contract(&recent.text, id));
        let haul = logged.map(|logged| map_logged_mission(&self.catalog, logged));
        let excerpt = contract
            .filter(|_| request.with.log)
            .map(|id| excerpt::excerpt(&recent.text, id, &words));
        let excerpt = excerpt.unwrap_or_default();
        let lines = excerpt.lines;
        let log = (!lines.is_empty()).then(|| Excerpt {
            contract: contract.unwrap_or_default().to_owned(),
            lines,
        });
        let is_plain = |c: char| c.is_alphanumeric() || " -_/".contains(c);
        let screen = request.screen.as_deref().unwrap_or_default();
        let screen = short(screen, 200);
        let screen: String = screen.chars().filter(|c| is_plain(*c)).collect();
        let screen = cut(&short(&screen, 40), 40).to_owned();
        let browser = request.browser.as_deref().unwrap_or_default();
        let browser = cut(&short(browser, 200), 200).to_owned();
        let some = |text: String| Some(text).filter(|text| !text.is_empty());
        let ship = request.ship.as_deref().and_then(known_ship);
        let ship = ship.filter(|ship| {
            // Only together with the plan can be told who has chosen it.
            SHARED_TELEMETRY || cleaner.ship().and_then(known_ship) == Some(*ship)
        });
        let report = Report {
            format: FORMAT,
            id: crate::community::secret()
                .map_err(|_| invalid("failed", "Could not make the report. Try again."))?,
            kind: request.kind,
            what,
            expected,
            app: App {
                version: env!("CARGO_PKG_VERSION"),
                system: SYSTEM,
                // The app knows better than the page which it is.
                device: match side {
                    Side::Computer => "computer",
                    Side::Paired => "phone",
                },
                browser: some(browser),
            },
            screen: some(screen),
            ship: ship.map(str::to_owned),
            fingerprint: fingerprint(request.kind, haul.as_ref(), found.map(|it| it.0)),
            mission,
            plan: request.with.plan.then(|| cleaner.plan()),
            errors: request.problems(&words),
            log,
            from: player.map(|name| short(&name, 64)),
        };
        if json!(report).to_string().len() > REPORT_BYTES {
            return Err(invalid(
                "too_large",
                "This report is too big. Leave out the plan or the game's log.",
            ));
        }
        let left_out = [
            (
                cleaner.is_untracked,
                "What comes from game telemetry, or may, is left out, such as your ship, where you are or the contract you track. Write it above if it matters.",
            ),
            (
                cleaner.is_cut,
                "The plan is very long, so a part of it is left out.",
            ),
            (
                excerpt.is_cut,
                "The game's log has very much about this contract, so a part of it is left out.",
            ),
            (
                excerpt.is_named,
                "Some lines of the game's log had names of players in them, which are left out.",
            ),
        ];
        let left_out = left_out.into_iter().filter(|(is_so, _)| *is_so);
        Ok((report, left_out.map(|(_, note)| note).collect()))
    }
}

async fn make_draft(
    Extension(desk): Extension<Desk>,
    request: Result<Json<Request>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = request.map_err(unreadable)?;
    let failed = || {
        refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed",
            "Could not make the report. Try again.",
        )
    };
    let shared = desk.feedback.0.clone();
    let (state, taker) = match shared.community.takes_reports().await {
        Offer::None => ("none", None),
        Offer::Unknown(taker) => ("unknown", Some(taker)),
        Offer::Takes(taker) => ("takes", Some(taker)),
    };
    let turn = MAKING.acquire().await.ok();
    let player = taker.as_ref().filter(|_| request.with.from);
    let player = player.map(|taker| taker.player.clone());
    let side = desk.side;
    let work = move || {
        let _turn = turn;
        shared.make(side, &request, player)
    };
    let (report, left_out) = tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| failed())??;
    // A paired device has never been told which community it is.
    let name = taker.as_ref().map(|taker| match side {
        Side::Computer => &*taker.name,
        Side::Paired => "your community",
    });
    let answer = json!({
        "report": report,
        "ways": {"community": name, "state": state, "public": true},
        "left_out": left_out,
    });
    desk.keep(Draft {
        report,
        account: taker.map(|taker| taker.account),
        is_offered: state == "takes",
        sent: AsyncMutex::new(false),
    });
    Ok(Json(answer))
}

#[derive(Deserialize, Serialize)]
struct Picture {
    #[serde(rename = "type")]
    kind: String,
    data: String,
}

#[derive(Deserialize)]
struct SendRequest {
    id: String,
    #[serde(default)]
    screenshot: Option<Picture>,
}

fn base64_value(digit: u8) -> Option<u32> {
    Some(match digit {
        b'A'..=b'Z' => u32::from(digit - b'A'),
        b'a'..=b'z' => u32::from(digit - b'a') + 26,
        b'0'..=b'9' => u32::from(digit - b'0') + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

/// How long the data is, and its first twelve bytes. `None` if it isn't base64.
fn peek(data: &str) -> Option<(usize, Vec<u8>)> {
    let digits = data.trim_end_matches('=');
    let padding = data.len() - digits.len();
    if !data.len().is_multiple_of(4)
        || padding > 2
        || !digits.bytes().all(|digit| base64_value(digit).is_some())
    {
        return None;
    }
    let mut start = Vec::new();
    for group in digits.as_bytes()[..digits.len().min(16)].as_chunks::<4>().0 {
        let values = group.iter().filter_map(|digit| base64_value(*digit));
        let value = values.fold(0, |all, value| all << 6 | value);
        start.extend_from_slice(&value.to_be_bytes()[1..]);
    }
    Some((data.len() / 4 * 3 - padding, start))
}

impl Picture {
    fn check(&self) -> Result<(), ApiError> {
        let wrong = || {
            invalid(
                "bad_picture",
                "This picture can't be sent. Use a JPEG, PNG or WebP picture.",
            )
        };
        let (length, start) = peek(&self.data).ok_or_else(wrong)?;
        let is_right = match &*self.kind {
            "image/jpeg" => start.starts_with(&[0xff, 0xd8, 0xff]),
            "image/png" => start.starts_with(b"\x89PNG\r\n\x1a\n"),
            "image/webp" => start.starts_with(b"RIFF") && start.ends_with(b"WEBP"),
            _ => false,
        };
        if !is_right {
            return Err(wrong());
        }
        if length > PICTURE_BYTES {
            return Err(invalid(
                "too_large",
                "This picture is too big. Use a smaller one.",
            ));
        }
        Ok(())
    }
}

async fn send_draft(
    Extension(desk): Extension<Desk>,
    request: Result<Json<SendRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = request.map_err(unreadable)?;
    let draft = desk.find(&request.id)?;
    if let Some(picture) = &request.screenshot {
        picture.check()?;
    }
    let community = desk.feedback.0.community.clone();
    let work = async move {
        let Some(account) = &draft.account else {
            return Err(Refusal::not_offered());
        };
        // Someone who clicks twice waits for the first one, and sends it once.
        let mut sent = draft.sent.lock().await;
        if !*sent {
            let body = json!({"report": draft.report, "screenshot": request.screenshot});
            let is_offered = draft.is_offered;
            community.send_report(account, is_offered, &body).await?;
            *sent = true;
        }
        Ok(())
    };
    // What is begun is finished even if the page is closed.
    let done = tokio::spawn(work).await.unwrap_or_else(|_| {
        Err(Refusal::new(
            "failed",
            "The companion could not finish this. Try again.",
        ))
    });
    done.map_err(|refusal| {
        // The page makes another report then, which has the ways that are left.
        let status = match &*refusal.code {
            "not_offered" | "not_found" | "other_community" => StatusCode::NOT_FOUND,
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        refuse(status, &refusal.code, &refusal.message)
    })?;
    Ok(Json(json!({"sent": true})))
}

async fn save_draft(
    Extension(desk): Extension<Desk>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let draft = desk.find(&id)?;
    let text = serde_json::to_string_pretty(&draft.report).unwrap_or_default();
    let start: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect();
    let name = format!("attachment; filename=\"star-map-companion-report-{start}.json\"");
    let mut response = text.into_response();
    let headers = response.headers_mut();
    let json = HeaderValue::from_static("application/json");
    headers.insert(header::CONTENT_TYPE, json);
    let nosniff = HeaderValue::from_static("nosniff");
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, nosniff);
    if let Ok(name) = HeaderValue::from_str(&name) {
        headers.insert(header::CONTENT_DISPOSITION, name);
    }
    Ok(response)
}

async fn open_draft(
    Extension(desk): Extension<Desk>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let draft = desk.find(&id)?;
    Ok(Json(json!({"url": public_url(&draft.report)})))
}

fn encode(c: char, into: &mut String) {
    if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~') {
        into.push(c);
        return;
    }
    let mut bytes = [0; 4];
    for byte in c.encode_utf8(&mut bytes).bytes() {
        into.push_str(&format!("%{byte:02X}"));
    }
}

fn encoded(text: &str) -> String {
    let mut result = String::new();
    text.chars().for_each(|c| encode(c, &mut result));
    result
}

const SHORTENED: &str = "… (the rest is in the file)";

/// As much of `text` as fits in `room`, encoded.
fn fitting(text: &str, room: usize) -> String {
    let whole = encoded(text);
    if whole.len() <= room {
        return whole;
    }
    let end = encoded(SHORTENED);
    let mut result = String::new();
    for c in text.chars() {
        let before = result.len();
        encode(c, &mut result);
        if result.len() + end.len() > room {
            result.truncate(before);
            break;
        }
    }
    result + &end
}

/// A new issue on GitHub with the short facts, for the player to look at and
/// send. Everybody can read those, so it has neither the plan and the log nor
/// the player's name, and says how to add the rest.
fn public_url(report: &Report) -> String {
    let App {
        version,
        system,
        device,
        browser,
    } = &report.app;
    let mut facts = format!(
        "\n\n**Facts**\n- About: {}\n- App: {version} on {system}, {device}\n",
        report.kind.name()
    );
    // Written as code, so that GitHub makes nothing else of it.
    let ship = report.ship.as_deref().unwrap_or_default();
    let fingerprint = report.fingerprint.as_deref().unwrap_or_default();
    for (name, value) in [
        ("Browser", browser.as_deref().unwrap_or_default()),
        ("Screen", report.screen.as_deref().unwrap_or_default()),
        ("Ship", ship),
        ("Fingerprint", fingerprint),
    ] {
        if !value.is_empty() {
            facts += &format!("- {name}: `{}`\n", value.replace('`', "'"));
        }
    }
    facts += "\nTo help more, save the report as a file in the app and drop it here. Look through it first, because everybody can read it.\n";
    let first = report.what.lines().next().unwrap_or_default();
    let title = format!("{}: {}", report.kind.name(), short(first, 80));
    let mut url = format!(
        "https://github.com/{REPOSITORY}/issues/new?title={}&body=",
        encoded(&title)
    );
    url += &encoded("**What happened**\n");
    let facts = encoded(&facts);
    let heading = encoded("\n\n**What I expected**\n");
    let room = URL - url.len() - facts.len() - heading.len();
    let expected = report.expected.as_deref().unwrap_or_default();
    let wanted = encoded(expected).len();
    // Whichever is shorter leaves its room to the other.
    let what = fitting(&report.what, room - wanted.min(room / 3));
    if !expected.is_empty() {
        let expected = fitting(expected, room - what.len());
        url = url + &what + &heading + &expected;
    } else {
        url += &what;
    }
    url + &facts
}

#[cfg(test)]
mod tests;
