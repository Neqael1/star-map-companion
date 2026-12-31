//! The one flight plan that every open device shows and changes.
//!
//! The companion hands out a revision with it and refuses a change based on an
//! older one, so that the device merges first and nobody's work is overwritten.
//! It looks inside the plan for one thing only: which stops are finished in the
//! parts of community hauls that the player flies, see `flown`. Nothing else in
//! the plan means anything here, and nothing in it is ever changed or logged.
//! What a report about a problem may have of it is decided in `feedback`.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Query},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::{sync::watch, time::timeout};

const WAIT: Duration = Duration::from_secs(20);
const MAX_BODY_BYTES: usize = 1024 * 1024;
const DEFAULT_PORT: u16 = 4173;
const SAVE_ERROR: &str = "Could not save the plan on this computer. Check that the disk isn't full and the settings folder is writable.";

pub type Plan = Map<String, Value>;

/// The saved file and the answer to a request have the same content.
#[derive(Default, Deserialize, Serialize)]
struct Stored {
    revision: u64,
    plan: Option<Plan>,
}

/// The places of one kind of stop, and whether it is finished there.
pub type Stops = BTreeMap<String, bool>;

/// What ties a mission to the part of a haul that the player has claimed.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Claim {
    /// For which account of which community.
    pub server: String,
    pub id: String,
    pub part: String,
    pub claim: String,
}

/// How far the player is with a part.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Progress {
    pub pickups: Stops,
    pub deliveries: Stops,
}

/// The parts of hauls in one revision of the plan.
pub struct Flown {
    pub revision: u64,
    pub parts: BTreeMap<Claim, Progress>,
}

/// How far the player was with a part when it was taken out of the plan.
#[derive(Clone)]
pub struct Left {
    /// The last one that had it.
    pub revision: u64,
    pub progress: Progress,
    /// Like that of `Changes`, up to then.
    pub turned: Progress,
}

/// What has happened to the parts of hauls in the plan for a while.
#[derive(Clone, Default)]
pub struct Changes {
    /// Those that were taken out, even if they are back by now.
    pub left: BTreeMap<Claim, Left>,
    /// What stops in the others first turned into, whether that is still so or
    /// not. A part that has come into the plan has all its stops here.
    pub turned: BTreeMap<Claim, Progress>,
}

impl Changes {
    fn note(&mut self, revision: u64, before: BTreeMap<Claim, Progress>, now: &Flown) {
        for (claim, progress) in &now.parts {
            let before = before.get(claim);
            if before == Some(progress) {
                continue;
            }
            let turned = self.turned.entry(claim.clone()).or_default();
            let (pickups, deliveries) = before.map(|it| (&it.pickups, &it.deliveries)).unzip();
            note_turns(&mut turned.pickups, pickups, &progress.pickups);
            note_turns(&mut turned.deliveries, deliveries, &progress.deliveries);
        }
        for (claim, progress) in before {
            if !now.parts.contains_key(&claim) {
                let turned = self.turned.remove(&claim).unwrap_or_default();
                let left = Left {
                    revision,
                    progress,
                    turned,
                };
                self.left.insert(claim, left);
            }
        }
    }
}

fn note_turns(turned: &mut Stops, before: Option<&Stops>, now: &Stops) {
    for (place, completed) in now {
        if before.and_then(|before| before.get(place)) != Some(completed) {
            turned.entry(place.clone()).or_insert(*completed);
        }
    }
}

fn parts_in(plan: Option<&Plan>) -> BTreeMap<Claim, Progress> {
    let mut parts: BTreeMap<Claim, Progress> = BTreeMap::new();
    let missions = plan.and_then(|plan| plan.get("missions"));
    for mission in missions.and_then(Value::as_array).into_iter().flatten() {
        let Ok(claim) = Claim::deserialize(&mission["haul"]) else {
            continue;
        };
        let part = parts.entry(claim).or_default();
        add_stops(&mut part.pickups, &mission["pickups"]);
        add_stops(&mut part.deliveries, &mission["deliveries"]);
    }
    parts
}

#[derive(Clone)]
pub struct Current {
    stored: Arc<Stored>,
    /// Set when the app is quitting, so nothing keeps waiting for a change.
    closed: bool,
    /// Since `take_changes`.
    changes: Changes,
}

struct SaveFile {
    path: Option<PathBuf>,
    /// What is on disk could not be read. Keep it for the player and save beside it.
    unreadable: bool,
}

struct Shared {
    /// Held while a change is compared, saved and published.
    file: Mutex<SaveFile>,
    current: watch::Sender<Current>,
}

#[derive(Clone)]
pub struct SharedPlan(Arc<Shared>);

enum Refused {
    Outdated(Arc<Stored>),
    NotSaved,
}

impl SharedPlan {
    /// Open the plan that belongs to the companion listening on `port`.
    pub fn open(port: u16) -> Self {
        let name = if port == DEFAULT_PORT {
            "plan.json".to_owned()
        } else {
            format!("plan-{port}.json")
        };
        Self::load(crate::settings::folder().map(|folder| folder.join(name)))
    }

    /// Without a `path`, the plan lasts as long as the companion.
    pub fn load(path: Option<PathBuf>) -> Self {
        let (stored, unreadable) = match path.as_deref().map(fs::read) {
            Some(Ok(bytes)) => match serde_json::from_slice(&bytes) {
                Ok(stored) => (Some(stored), false),
                Err(_) => (None, true),
            },
            Some(Err(error)) => (None, error.kind() != ErrorKind::NotFound),
            None => (None, false),
        };
        // A plan that starts over must not reuse a revision that a device still
        // remembers from the lost one, so count from the clock instead of zero.
        let stored = stored.unwrap_or_else(|| Stored {
            revision: unix_time().as_millis() as u64,
            plan: None,
        });
        let (current, _) = watch::channel(Current {
            stored: Arc::new(stored),
            closed: false,
            changes: Changes::default(),
        });
        Self(Arc::new(Shared {
            file: Mutex::new(SaveFile { path, unreadable }),
            current,
        }))
    }

    /// The plan routes, for both the desktop and the paired devices.
    pub fn routes<S: Clone + Send + Sync + 'static>(&self) -> Router<S> {
        Router::new()
            .route("/api/shared-plan", get(read_plan).put(change_plan))
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .layer(Extension(self.clone()))
    }

    /// Told of every change to the plan.
    pub fn watch(&self) -> watch::Receiver<Current> {
        self.0.current.subscribe()
    }

    /// The whole plan as it is now, for a report that the player makes.
    pub fn plan(&self) -> Option<Plan> {
        self.0.current.borrow().stored.plan.clone()
    }

    /// The parts of hauls in the plan. One can be divided into several trips. A
    /// stop is finished once every trip has finished it.
    pub fn flown(&self) -> Flown {
        let stored = self.0.current.borrow().stored.clone();
        Flown {
            revision: stored.revision,
            parts: parts_in(stored.plan.as_ref()),
        }
    }

    /// The same, with what has happened to them since the last time. No change is
    /// ever missed, however fast they follow each other.
    pub fn take_changes(&self) -> (Flown, Changes) {
        let mut taken = None;
        self.0.current.send_if_modified(|current| {
            let changes = std::mem::take(&mut current.changes);
            taken = Some((current.stored.clone(), changes));
            false
        });
        let (stored, changes) = taken.expect("it has just been taken");
        let flown = Flown {
            revision: stored.revision,
            parts: parts_in(stored.plan.as_ref()),
        };
        (flown, changes)
    }

    /// Answer every waiting request now, so that quitting doesn't wait for them.
    pub fn close(&self) {
        self.0.current.send_modify(|current| current.closed = true);
    }

    /// Change the plan as a device does that knows the current one.
    #[cfg(test)]
    pub fn set(&self, plan: Value) {
        let base = self.0.current.borrow().stored.revision;
        let plan = serde_json::from_value(plan).unwrap();
        assert!(self.replace(base, plan).is_ok());
    }

    /// The current plan, or the next one if the caller already has revision `after`.
    async fn read(&self, after: Option<u64>) -> Arc<Stored> {
        let mut current = self.0.current.subscribe();
        if let Some(after) = after {
            let changed = current.wait_for(|now| now.closed || now.stored.revision != after);
            let _ = timeout(WAIT, changed).await;
        }
        current.borrow().stored.clone()
    }

    /// Replace the plan if `base` is still the current revision. Blocks on the disk.
    fn replace(&self, base: u64, plan: Plan) -> Result<u64, Refused> {
        let mut file = self.0.file.lock().unwrap_or_else(PoisonError::into_inner);
        let stored = self.0.current.borrow().stored.clone();
        if stored.revision != base {
            return Err(Refused::Outdated(stored));
        }
        if stored.plan.as_ref() == Some(&plan) {
            return Ok(base);
        }
        let next = Stored {
            revision: base + 1,
            plan: Some(plan),
        };
        file.save(&next).map_err(|_| Refused::NotSaved)?;
        let before = parts_in(stored.plan.as_ref());
        let now = Flown {
            revision: next.revision,
            parts: parts_in(next.plan.as_ref()),
        };
        self.0.current.send_modify(|current| {
            current.changes.note(base, before, &now);
            current.stored = Arc::new(next);
        });
        Ok(base + 1)
    }
}

fn add_stops(known: &mut Stops, stops: &Value) {
    for stop in stops.as_array().into_iter().flatten() {
        if let Some(place) = stop["location"].as_str() {
            let completed = stop["completed"] == true;
            let known = known.entry(place.to_owned()).or_insert(true);
            *known &= completed;
        }
    }
}

impl SaveFile {
    fn save(&mut self, stored: &Stored) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            // Without a settings folder the plan still works until the app closes.
            return Ok(());
        };
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        if self.unreadable {
            set_aside(path)?;
            self.unreadable = false;
        }
        // Write beside the plan so that a crash leaves either the old or the new one.
        // The port keeps a second companion away, so the name needs nothing unique.
        let temporary = path.with_extension("json.tmp");
        let mut file = File::create(&temporary)?;
        file.write_all(&serde_json::to_vec(stored)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    }
}

/// Rename a plan that can't be read, without replacing one set aside earlier.
fn set_aside(path: &Path) -> std::io::Result<()> {
    let seconds = unix_time().as_secs();
    let name = |number: u32| path.with_extension(format!("unreadable-{seconds}-{number}.json"));
    let free = (1..100)
        .map(name)
        .find(|name| !name.exists())
        .ok_or(ErrorKind::AlreadyExists)?;
    match fs::rename(path, free) {
        // The player may have moved it away already.
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn unix_time() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct Since {
    after: Option<u64>,
}

#[derive(Deserialize)]
struct PlanChange {
    base: u64,
    plan: Plan,
}

async fn read_plan(
    Extension(shared): Extension<SharedPlan>,
    Query(since): Query<Since>,
) -> Response {
    let stored = shared.read(since.after).await;
    plan_response(StatusCode::OK, &stored)
}

async fn change_plan(
    Extension(shared): Extension<SharedPlan>,
    Json(change): Json<PlanChange>,
) -> Response {
    // Once started, a change is finished even if the device stops listening.
    let changed =
        tokio::task::spawn_blocking(move || shared.replace(change.base, change.plan)).await;
    match changed {
        Ok(Ok(revision)) => Json(serde_json::json!({ "revision": revision })).into_response(),
        Ok(Err(Refused::Outdated(stored))) => plan_response(StatusCode::CONFLICT, &stored),
        Ok(Err(Refused::NotSaved)) | Err(_) => {
            crate::api_error(StatusCode::INTERNAL_SERVER_ERROR, SAVE_ERROR.into()).into_response()
        }
    }
}

fn plan_response(status: StatusCode, stored: &Stored) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(stored)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use serde_json::json;
    use tokio::time::Instant;
    use tower::ServiceExt;

    /// A folder of its own for each test, removed afterwards.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("star-map-plan-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            Self(folder)
        }

        fn file(&self) -> PathBuf {
            self.0.join("plan.json")
        }

        fn open(&self) -> SharedPlan {
            SharedPlan::load(Some(self.file()))
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn send(shared: &SharedPlan, request: Request<Body>) -> (StatusCode, Value) {
        let app: Router = shared.routes();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }

    async fn get_plan(shared: &SharedPlan, query: &str) -> Value {
        let uri = format!("/api/shared-plan{query}");
        let (status, body) = send(shared, Request::get(uri).body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::OK);
        body
    }

    async fn put_plan(shared: &SharedPlan, base: u64, plan: Value) -> (StatusCode, Value) {
        let request = Request::put("/api/shared-plan")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "base": base, "plan": plan }).to_string(),
            ))
            .unwrap();
        send(shared, request).await
    }

    fn revision(body: &Value) -> u64 {
        body["revision"].as_u64().unwrap()
    }

    #[tokio::test]
    async fn a_change_needs_the_current_revision_and_survives_a_restart() {
        let folder = Folder::new("restart");
        let shared = folder.open();
        let empty = get_plan(&shared, "").await;
        assert!(empty["plan"].is_null());
        let first = revision(&empty);

        let (status, saved) = put_plan(&shared, first, json!({ "start": "everus" })).await;
        assert_eq!((status, revision(&saved)), (StatusCode::OK, first + 1));
        let (status, same) = put_plan(&shared, first + 1, json!({ "start": "everus" })).await;
        assert_eq!((status, revision(&same)), (StatusCode::OK, first + 1));

        let current = json!({ "revision": first + 1, "plan": { "start": "everus" } });
        let (status, conflict) = put_plan(&shared, first, json!({ "start": "baijini" })).await;
        assert_eq!((status, &conflict), (StatusCode::CONFLICT, &current));
        assert_eq!(get_plan(&shared, "").await, current);

        assert_eq!(get_plan(&folder.open(), "").await, current);
        assert_eq!(folder.names(), ["plan.json"]);
    }

    #[tokio::test]
    async fn only_an_object_within_the_limit_is_a_plan() {
        let shared = SharedPlan::load(None);
        let base = revision(&get_plan(&shared, "").await);
        for plan in [json!(null), json!([]), json!("plan")] {
            let (status, _) = put_plan(&shared, base, plan).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        }
        let large = json!({ "notes": "x".repeat(MAX_BODY_BYTES) });
        let (status, _) = put_plan(&shared, base, large).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        let fits = json!({ "notes": "x".repeat(MAX_BODY_BYTES / 2) });
        assert_eq!(put_plan(&shared, base, fits).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn an_unreadable_file_is_set_aside_and_its_revisions_are_not_reused() {
        let folder = Folder::new("unreadable");
        fs::create_dir_all(&folder.0).unwrap();
        fs::write(folder.file(), "{\"revision\": 7, \"pl").unwrap();
        let shared = folder.open();
        let empty = get_plan(&shared, "").await;
        assert!(empty["plan"].is_null() && revision(&empty) > 1_000_000);

        let (status, _) = put_plan(&shared, revision(&empty), json!({ "start": "a" })).await;
        assert_eq!(status, StatusCode::OK);
        let names = folder.names();
        assert_eq!(names.len(), 2, "{names:?}");
        let kept = names
            .iter()
            .find(|name| name.starts_with("plan.unreadable-"))
            .unwrap();
        assert_eq!(
            fs::read_to_string(folder.0.join(kept)).unwrap(),
            "{\"revision\": 7, \"pl"
        );
        assert_eq!(get_plan(&folder.open(), "").await["plan"]["start"], "a");
    }

    #[tokio::test]
    async fn a_change_that_cannot_be_saved_is_refused() {
        let folder = Folder::new("unsaved");
        // A file where the settings folder should be.
        fs::write(&folder.0, "").unwrap();
        let shared = folder.open();
        let base = revision(&get_plan(&shared, "").await);
        let (status, body) = put_plan(&shared, base, json!({ "start": "a" })).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body["error"], SAVE_ERROR);
        assert!(get_plan(&shared, "").await["plan"].is_null());
        fs::remove_file(&folder.0).unwrap();
        let (status, _) = put_plan(&shared, base, json!({ "start": "a" })).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_ends_with_a_change_a_timeout_or_quitting() {
        let shared = SharedPlan::load(None);
        let base = revision(&get_plan(&shared, "").await);
        let waiting = |after: u64| {
            let shared = shared.clone();
            tokio::spawn(async move { get_plan(&shared, &format!("?after={after}")).await })
        };

        let started = Instant::now();
        assert_eq!(revision(&waiting(base - 1).await.unwrap()), base);
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert_eq!(revision(&waiting(base).await.unwrap()), base);
        assert_eq!(started.elapsed(), WAIT);

        let requests = [waiting(base), waiting(base)];
        tokio::task::yield_now().await;
        put_plan(&shared, base, json!({ "start": "a" })).await;
        for request in requests {
            assert_eq!(request.await.unwrap()["plan"]["start"], "a");
        }

        let started = Instant::now();
        let request = waiting(base + 1);
        tokio::task::yield_now().await;
        shared.close();
        assert_eq!(revision(&request.await.unwrap()), base + 1);
        assert_eq!(revision(&waiting(base + 1).await.unwrap()), base + 1);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test]
    async fn quitting_does_not_wait_for_a_device_that_listens() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let shared = SharedPlan::load(None);
        let base = revision(&get_plan(&shared, "").await);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (quit, quitting) = tokio::sync::oneshot::channel::<()>();
        let (app, plan): (Router, _) = (shared.routes(), shared.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = quitting.await;
                    plan.close();
                })
                .await
        });
        let mut device = tokio::net::TcpStream::connect(address).await.unwrap();
        let request =
            format!("GET /api/shared-plan?after={base} HTTP/1.1\r\nHost: {address}\r\n\r\n");
        device.write_all(request.as_bytes()).await.unwrap();
        while shared.0.current.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
        quit.send(()).unwrap();
        let mut answer = String::new();
        let finished = async {
            device.read_to_string(&mut answer).await.unwrap();
            server.await.unwrap().unwrap();
        };
        timeout(Duration::from_secs(5), finished).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    }

    #[tokio::test]
    async fn only_one_of_many_simultaneous_changes_wins() {
        let shared = SharedPlan::load(None);
        let base = revision(&get_plan(&shared, "").await);
        let changes: Vec<_> = (0..20)
            .map(|number| {
                let shared = shared.clone();
                tokio::spawn(async move { put_plan(&shared, base, json!({ "n": number })).await.0 })
            })
            .collect();
        let mut stored = 0;
        for change in changes {
            stored += usize::from(change.await.unwrap() == StatusCode::OK);
        }
        assert_eq!(stored, 1);
        assert_eq!(revision(&get_plan(&shared, "").await), base + 1);
    }

    #[test]
    fn no_change_to_a_part_of_a_haul_is_missed() {
        let shared = SharedPlan::load(None);
        let claim = |claim: &str| Claim {
            server: "s".into(),
            id: "h1".into(),
            part: "p1".into(),
            claim: claim.into(),
        };
        let mission = |name: &str, everus: bool, lorville: bool| {
            json!({"haul": claim(name), "pickups": [{"location": "everus", "completed": everus}],
                "deliveries": [{"location": "lorville", "completed": lorville}]})
        };
        let set = |missions: &[Value]| shared.set(json!({ "missions": missions }));
        let progress = |everus: Option<bool>, lorville: Option<bool>| {
            let stops = |place: &str, done: Option<bool>| -> Stops {
                done.into_iter().map(|done| (place.into(), done)).collect()
            };
            Progress {
                pickups: stops("everus", everus),
                deliveries: stops("lorville", lorville),
            }
        };
        set(&[mission("a", false, true)]);
        let (_, changes) = shared.take_changes();
        let turned = &changes.turned[&claim("a")];
        assert_eq!(*turned, progress(Some(false), Some(true)), "it is new");
        assert!(shared.take_changes().1.turned.is_empty());

        // There and back, and what it was first is what counts.
        set(&[mission("a", true, true)]);
        set(&[mission("a", false, true), mission("b", true, false)]);
        set(&[mission("a", true, true), mission("b", true, false)]);
        set(&[mission("a", false, true), mission("b", true, false)]);
        // Taken out, and put back with something else.
        set(&[mission("a", false, true)]);
        set(&[mission("a", false, true), mission("b", true, true)]);
        let (flown, changes) = shared.take_changes();
        assert_eq!(flown.parts.len(), 2);
        assert_eq!(changes.turned[&claim("a")], progress(Some(true), None));
        let turned = &changes.turned[&claim("b")];
        assert_eq!(*turned, progress(Some(true), Some(true)));
        assert_eq!(changes.left.len(), 1);
        let left = &changes.left[&claim("b")];
        assert_eq!(left.progress, progress(Some(true), Some(false)));
        assert_eq!(left.turned, left.progress);
    }
}
