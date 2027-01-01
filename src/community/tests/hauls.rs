//! Hauls against a small server that keeps to the rules of the real one.

use super::live::eventually;
use super::*;
use crate::{community::hauls::*, shared_plan::Claim};
use tokio::sync::Barrier;

const HAULS: &str = "/api/community/hauls";
const LIST: &str = "GET /v1/hauls ";
const PROGRESS: &str = "/progress";
/// Long enough for whatever shouldn't happen.
const A_WHILE: Duration = Duration::from_millis(400);

/// What the server has of hauls.
#[derive(Default)]
pub struct Script {
    /// Without it, this is a server from before there were any.
    known: bool,
    revision: u64,
    /// How often it was restored from a backup.
    restores: u32,
    /// Says so with every answer.
    always_restored: bool,
    hauls: Vec<Value>,
    claims: u32,
    /// Who has been removed from which crew, by haul and part.
    removed: Vec<((usize, usize), String)>,
    /// So many of the next requests with progress wait for each other, so that
    /// they are all decided by the same version of the haul.
    races: Option<(Arc<Barrier>, usize)>,
    /// Who is removed from a crew just before the next progress arrives.
    ousts: Option<(usize, usize, &'static str)>,
    /// Whether it is new enough to list the free parts.
    lists_free_parts: bool,
    /// Answers to requests with this in them, instead of the right one.
    wrong: Option<(&'static str, Fault)>,
    /// Answers with this to the next requests for the list or a haul.
    says: Option<Value>,
    says_once: Option<Value>,
    /// Takes in progress once, but the answer never arrives, nor does any other
    /// until `wrong` is changed.
    loses_answers: bool,
    /// It is from before a haul's version was sent with progress.
    ignores_versions: bool,
    /// What is marked in a browser just before the next progress arrives, one
    /// after the other.
    meddles: Vec<(usize, usize, &'static str, bool)>,
    /// The app's settings, and what they had when progress last arrived.
    settings: PathBuf,
    saved: Vec<settings::HaulProgress>,
}

fn refuse(status: u16, code: &str) -> Response {
    json_answer(status, json!({"error": code, "message": "No."}))
}

/// The two lists of stops of a part.
const STOPS: [&str; 2] = ["pickups", "deliveries"];

fn each_stop(part: &Value) -> impl Iterator<Item = &Value> {
    STOPS.iter().flat_map(|&key| part[key].as_array().unwrap())
}

fn count(haul: &Value, counts: impl Fn(&Value) -> bool) -> usize {
    let parts = haul["parts"].as_array().unwrap();
    parts.iter().filter(|part| counts(part)).count()
}

fn all_done(stops: &Value) -> bool {
    let stops = stops.as_array().unwrap();
    stops.iter().all(|stop| stop["done"] == true)
}

/// Whether this account is in the crew of the part.
fn is_mate(part: &Value, id: &Value) -> bool {
    let mut crew = part["crew"].as_array().into_iter().flatten();
    crew.any(|mate| mate["id"] == *id)
}

fn summary(haul: &Value, me: &Value) -> Value {
    let places = |key: &str| -> Vec<Value> {
        let parts = haul["parts"].as_array().unwrap().iter();
        let stops = parts.flat_map(|part| part[key].as_array().unwrap());
        let mut places: Vec<Value> = Vec::new();
        for stop in stops {
            if !places.contains(&stop["place"]) {
                places.push(stop["place"].clone());
            }
        }
        places
    };
    let over = |part: &Value| STOPS.iter().all(|key| all_done(&part[*key]));
    let mut summary = json!({
        "scu": 40 * haul["parts"].as_array().unwrap().len(),
        "from": places("pickups"), "to": places("deliveries"),
        "parts": count(haul, |_| true),
        "free": count(haul, |part| part["holder"].is_null()),
        "picked_up": count(haul, |part| all_done(&part["pickups"]) && !over(part)),
        "delivered": count(haul, over),
        "mine": count(haul, |part| part["holder"]["id"] == me["id"]),
    });
    for key in [
        "id",
        "version",
        "title",
        "poster",
        "posted_at",
        "closed_at",
        "outcome",
    ] {
        summary[key] = haul[key].clone();
    }
    let parts = haul["parts"].as_array().unwrap();
    // Only a server that knows crews says so.
    if parts.iter().any(|part| part.get("crew").is_some()) {
        let open = parts
            .iter()
            .filter(|part| haul["closed_at"].is_null() && !part["holder"].is_null() && !over(part));
        let seats: u64 = open
            .map(|part| {
                let taken = part["crew"].as_array().unwrap().len() as u64;
                part["seats"].as_u64().unwrap().saturating_sub(taken)
            })
            .sum();
        summary["seats"] = json!(seats);
        summary["crewed"] = json!(count(haul, |part| is_mate(part, &me["id"])));
    }
    summary
}

impl Script {
    /// What this request has to wait for, if anything.
    pub fn racer(&mut self, line: &str) -> Option<Arc<Barrier>> {
        let (race, left) = self.races.as_mut().filter(|_| line.ends_with(PROGRESS))?;
        *left = left.checked_sub(1)?;
        Some(race.clone())
    }

    /// Something has changed.
    fn raise(&mut self, haul: usize) {
        self.revision += 1;
        let version = self.hauls[haul]["version"].as_u64().unwrap();
        self.hauls[haul]["version"] = json!(version + 1);
    }

    fn claim(&mut self, haul: usize, part: usize, holder: Option<&str>) -> Value {
        self.claims += 1;
        let claim = holder.map(|_| format!("c{}", self.claims));
        let part_number = part;
        let part = &mut self.hauls[haul]["parts"][part];
        part["holder"] = json!(holder.map(|id| json!({"id": id, "name": "Mira"})));
        part["claim"] = json!(claim);
        // The crew and the seats go with the claim.
        if part.get("crew").is_some() {
            part["crew"] = json!([]);
            part["seats"] = json!(0);
        }
        self.removed.retain(|it| it.0 != (haul, part_number));
        for key in STOPS {
            for stop in part[key].as_array_mut().unwrap() {
                stop["done"] = json!(false);
            }
        }
        self.raise(haul);
        json!(claim)
    }

    /// Somebody marks a stop in a browser.
    fn mark(&mut self, haul: usize, part: usize, place: &str, done: bool) {
        for key in STOPS {
            let stops = &mut self.hauls[haul]["parts"][part][key];
            for stop in stops.as_array_mut().unwrap() {
                if stop["place"]["id"] == place {
                    stop["done"] = json!(done);
                }
            }
        }
        self.close_if_done(haul);
        self.raise(haul);
    }

    fn close_if_done(&mut self, haul: usize) {
        let haul = &mut self.hauls[haul];
        let parts = haul["parts"].as_array().unwrap();
        if parts
            .iter()
            .flat_map(each_stop)
            .all(|it| it["done"] == true)
        {
            haul["closed_at"] = json!(9_000);
            haul["outcome"] = json!("delivered");
        }
    }

    /// Somebody takes a seat, or changes what they do there.
    fn join(&mut self, haul: usize, part: usize, id: &str, role: &str) {
        let crew = self.hauls[haul]["parts"][part]["crew"]
            .as_array_mut()
            .unwrap();
        match crew.iter_mut().find(|mate| mate["id"] == id) {
            Some(mate) => mate["role"] = json!(role),
            None => crew.push(json!({"id": id, "name": format!("Name {id}"), "role": role})),
        }
        self.raise(haul);
    }

    /// Somebody leaves a crew, or is removed from it.
    fn leave(&mut self, haul: usize, part: usize, id: &str) {
        let crew = self.hauls[haul]["parts"][part]["crew"]
            .as_array_mut()
            .unwrap();
        crew.retain(|mate| mate["id"] != id);
        self.raise(haul);
    }

    /// The parts that nobody has.
    fn free_parts(&self) -> Vec<Value> {
        let open = self.hauls.iter().rev();
        let open = open.filter(|haul| haul["closed_at"].is_null());
        open.flat_map(|haul| {
            let parts = haul["parts"].as_array().unwrap();
            let free = parts.iter().enumerate();
            let free = free.filter(|(_, part)| part["holder"].is_null());
            free.map(move |(at, part)| {
                json!({"haul": haul["id"], "title": haul["title"], "poster": haul["poster"],
                    "number": at + 1, "of": parts.len(), "part": part})
            })
        })
        .collect()
    }

    pub fn answer(&mut self, line: &str, body: &Value, account: &Value) -> Option<Response> {
        let (method, path) = line.split_once(' ')?;
        let rest = path.strip_prefix("/v1/hauls")?;
        if !self.known {
            return Some(refuse(404, "not_found"));
        }
        match self.wrong.clone() {
            Some((at, Fault::Status(status, body))) if line.contains(at) => {
                return Some((StatusCode::from_u16(status).unwrap(), body).into_response());
            }
            Some((at, Fault::Busy(seconds))) if line.contains(at) => {
                let wait = [(header::RETRY_AFTER, seconds.to_string())];
                let body = Json(json!({"error": "rate_limited", "message": "x"}));
                return Some((StatusCode::TOO_MANY_REQUESTS, wait, body).into_response());
            }
            _ => {}
        }
        if method == "GET"
            && let Some(answer) = self.says_once.take().or(self.says.clone())
        {
            return Some(json_answer(200, answer));
        }
        if self.always_restored {
            self.restores += 1;
        }
        let epoch = json!(format!("e{}", self.restores));
        let me = json!({"id": account["id"], "name": account["name"]});
        let mut path = rest.split('/').skip(1);
        let first = path.next();
        // Servers from before crews take this for the ID of a haul.
        if first == Some("free-parts") && self.lists_free_parts {
            let list = json!({"epoch": epoch, "revision": self.revision,
                "parts": self.free_parts()});
            return Some(json_answer(200, list));
        }
        let Some(id) = first else {
            if method == "GET" {
                let listed = |open: bool| -> Vec<Value> {
                    let hauls = self.hauls.iter().rev();
                    let hauls = hauls.filter(|haul| haul["closed_at"].is_null() == open);
                    hauls.map(|haul| summary(haul, &me)).collect()
                };
                let list = json!({"epoch": epoch, "revision": self.revision, "open": listed(true),
                    "closed": listed(false)});
                return Some(json_answer(200, list));
            }
            let number = self.hauls.len() + 1;
            let mut new = haul(&format!("h{number}"), &[]);
            new["posted_at"] = json!(1_000 + number);
            for key in ["title", "note", "contract"] {
                new[key] = body[key].clone();
            }
            new["poster"] = me;
            new["epoch"] = epoch;
            self.hauls.push(new.clone());
            self.revision += 1;
            return Some(json_answer(201, new));
        };
        let Some(at) = self.hauls.iter().position(|haul| haul["id"] == id) else {
            return Some(refuse(404, "not_found"));
        };
        if line.ends_with(PROGRESS) && !self.meddles.is_empty() {
            let (haul, part, place, done) = self.meddles.remove(0);
            self.mark(haul, part, place, done);
        }
        if line.ends_with(PROGRESS)
            && let Some((haul, part, who)) = self.ousts.take()
        {
            self.removed.push(((haul, part), who.into()));
            self.leave(haul, part, who);
        }
        let open = self.hauls[at]["closed_at"].is_null();
        let action = (method, path.next(), path.next(), path.next());
        let part = action.2.and_then(|id| {
            let parts = self.hauls[at]["parts"].as_array().unwrap();
            parts.iter().position(|part| part["id"] == id)
        });
        match action {
            ("GET", None, ..) => {}
            _ if !open => return Some(refuse(409, "haul_closed")),
            ("PUT", Some("close"), ..) => {
                self.hauls[at]["closed_at"] = json!(9_000);
                self.hauls[at]["outcome"] = body["outcome"].clone();
                self.raise(at);
            }
            ("PUT", Some("parts"), _, Some("seats")) => {
                let part = &mut self.hauls[at]["parts"][part?];
                if part["claim"] != body["claim"] || part["holder"]["id"] != me["id"] {
                    return Some(refuse(409, "part_taken"));
                }
                let taken = part["crew"].as_array().unwrap().len() as u64;
                if body["seats"].as_u64().unwrap() < taken {
                    return Some(refuse(409, "seats_taken"));
                }
                if part["seats"] != body["seats"] {
                    part["seats"] = body["seats"].clone();
                    self.raise(at);
                }
            }
            ("PUT", Some("parts"), _, Some("crew")) => {
                let number = part?;
                let part = &self.hauls[at]["parts"][number];
                if part["holder"].is_null() || part["holder"]["id"] != body["holder"] {
                    return Some(refuse(409, "part_taken"));
                }
                if part["holder"]["id"] == me["id"] {
                    return Some(refuse(409, "own_part"));
                }
                let id = me["id"].as_str().unwrap();
                if self.removed.contains(&((at, number), id.into())) {
                    return Some(refuse(403, "not_allowed"));
                }
                let taken = part["crew"].as_array().unwrap().len() as u64;
                if !is_mate(part, &me["id"]) && taken >= part["seats"].as_u64().unwrap() {
                    return Some(refuse(409, "no_seat"));
                }
                self.join(at, number, id, body["role"].as_str().unwrap());
            }
            ("DELETE", Some("parts"), _, Some("crew")) => {
                let number = part?;
                let who = path.next()?.to_owned();
                let part = &self.hauls[at]["parts"][number];
                let removes = part["holder"]["id"] == me["id"];
                if !removes && me["id"] != who.as_str() {
                    return Some(refuse(403, "not_allowed"));
                }
                if removes {
                    self.removed.push(((at, number), who.clone()));
                }
                self.leave(at, number, &who);
            }
            ("POST", Some("parts"), _, Some("claim")) => {
                let holder = &self.hauls[at]["parts"][part?]["holder"];
                if holder.is_null() {
                    self.claim(at, part?, me["id"].as_str());
                } else if holder["id"] != me["id"] {
                    return Some(refuse(409, "part_taken"));
                }
            }
            ("DELETE", Some("parts"), _, Some("claim")) => {
                let current = &self.hauls[at]["parts"][part?]["claim"];
                if !body["claim"].is_null() && body["claim"] != *current {
                    return Some(refuse(409, "part_taken"));
                }
                self.claim(at, part?, None);
            }
            ("PUT", Some("parts"), _, Some("progress")) => {
                self.saved = settings::haul_progress(&self.settings);
                let version = self.hauls[at]["version"].clone();
                let part = &mut self.hauls[at]["parts"][part?];
                let is_flying = part["holder"]["id"] == me["id"] || is_mate(part, &me["id"]);
                if part["claim"] != body["claim"] || !is_flying {
                    return Some(refuse(409, "part_taken"));
                }
                let is_news = STOPS.iter().any(|&key| {
                    let stops = part[key].as_array().unwrap().iter();
                    let done: Vec<_> = stops.map(|stop| stop["done"].clone()).collect();
                    body[key] != json!(done)
                });
                if is_news && !self.ignores_versions && body["version"] != version {
                    return Some(refuse(409, "haul_changed"));
                }
                for key in STOPS {
                    let stops = part[key].as_array_mut().unwrap();
                    let done = body[key].as_array().unwrap();
                    assert_eq!(done.len(), stops.len());
                    for (stop, done) in stops.iter_mut().zip(done) {
                        stop["done"] = done.clone();
                    }
                }
                self.close_if_done(at);
                self.raise(at);
            }
            _ => unreachable!("{line}"),
        }
        if self.loses_answers && line.ends_with(PROGRESS) {
            self.loses_answers = false;
            self.wrong = Some(("/v1/hauls", Fault::Status(503, "gone")));
            return Some((StatusCode::BAD_GATEWAY, "gone").into_response());
        }
        // Another member's claim is nobody's business.
        let mut haul = self.hauls[at].clone();
        haul["epoch"] = epoch;
        for part in haul["parts"].as_array_mut().unwrap() {
            if part["holder"]["id"] != me["id"] && !is_mate(part, &me["id"]) {
                part["claim"] = Value::Null;
            }
        }
        Some(json_answer(200, haul))
    }
}

fn stop(place: &str) -> Value {
    json!({"place": {"id": place, "name": place.to_uppercase()},
        "cargo": [{"commodity": "Potassium", "amount": 20}],
        "boxes": [{"size": 4, "count": 5}], "done": false})
}

fn part(id: &str) -> Value {
    json!({"id": id, "holder": null, "claim": null,
        "pickups": [stop("arc-l1"), stop("everus")],
        "deliveries": [stop("lorville"), stop("baijini")]})
}

/// Posted by somebody else.
fn haul(id: &str, parts: &[&str]) -> Value {
    json!({"epoch": "e0", "id": id, "version": 1, "title": format!("Haul {id}"), "note": null,
        "contract": {"id": "contract-7", "definition": "Haul_AToB"},
        "poster": {"id": "a2", "name": "Bo"}, "posted_at": 1_000,
        "closed_at": null, "outcome": null,
        "parts": parts.iter().map(|id| part(id)).collect::<Vec<_>>()})
}

impl Fake {
    /// A server with a live connection and these hauls.
    async fn hauls(hauls: Vec<Value>) -> Self {
        let fake = Self::start().await;
        {
            let mut script = self::script(&fake);
            script.hauls.known = true;
            script.hauls.revision = 7;
            script.hauls.hauls = hauls;
        }
        fake.tell();
        fake
    }

    /// Say on the live connection which revision there is now.
    fn tell(&self) {
        let line = self.news();
        self.say(&line);
    }

    /// The same, but only to those that connect from now on.
    fn news(&self) -> String {
        let revision = self.script().hauls.revision;
        let state = json!({"type": "state", "online": ["a1"], "visible": true,
            "party": null, "hauls": revision});
        let line = format!("{state}\n");
        self.greet(&line);
        line
    }

    /// Somebody gives a part to this account, or takes it away.
    fn give(&self, haul: usize, part: usize, holder: Option<&str>) -> Value {
        let claim = self.script().hauls.claim(haul, part, holder);
        self.tell();
        claim
    }

    /// Somebody marks a stop of the first part in a browser.
    fn mark(&self, place: &str, done: bool) {
        self.script().hauls.mark(0, 0, place, done);
        self.tell();
    }

    /// Go back to these hauls, as from a backup. Nobody is told until they
    /// connect again.
    fn restore(&self, backup: Vec<Value>) {
        {
            let mut script = self.script();
            script.hauls.hauls = backup;
            script.hauls.revision += 1_000;
            script.hauls.restores += 1;
        }
        self.news();
    }

    fn wrong(&self, wrong: Option<(&'static str, Fault)>) {
        self.script().hauls.wrong = wrong;
    }

    /// The progress it was sent, in order.
    fn progress(&self) -> Vec<Value> {
        let script = self.script();
        let sent = script
            .sent
            .iter()
            .filter(|(line, _)| line.ends_with(PROGRESS));
        sent.map(|(_, body)| body.clone()).collect()
    }

    /// Which stops of this part it has as finished.
    fn done(&self, haul: usize, part: usize) -> Vec<bool> {
        let script = self.script();
        let stops = each_stop(&script.hauls.hauls[haul]["parts"][part]);
        stops.map(|stop| stop["done"] == true).collect()
    }

    /// The same, while the live connection holds and has nothing to say.
    async fn has_without_news(&self, haul: usize, part: usize, done: [bool; 4]) {
        eventually("quietly", async || {
            self.say("{\"type\":\"ping\"}\n");
            self.done(haul, part) == done
        })
        .await;
    }

    async fn has(&self, haul: usize, part: usize, done: [bool; 4]) {
        let what = format!("{done:?}");
        eventually(&what, async || self.done(haul, part) == done).await;
    }
}

fn script(fake: &Fake) -> MutexGuard<'_, super::Script> {
    fake.script()
}

/// A companion with a plan of its own.
struct Pilot {
    app: App,
    plan: SharedPlan,
    file: PathBuf,
}

/// The mission for a claimed part, with its stops in another order than the
/// server has them.
fn mission(claim: &Claim, done: &[&str]) -> Value {
    let stop = |place: &str| {
        json!({"location": place, "completed": done.contains(&place),
        "cargo": [{"commodity": "Secret Cargo"}]})
    };
    json!({"id": format!("mission-{}", claim.claim), "title": "Secret Title", "reward": 987_654,
        "haul": claim, "pickups": [stop("everus"), stop("arc-l1")],
        "deliveries": [stop("lorville"), stop("baijini")]})
}

impl Pilot {
    /// Signed in, with a live connection.
    async fn new(name: &str, fake: &Fake) -> Self {
        let app = App::new(name);
        app.community.start();
        app.sign_in(fake).await;
        Self::with(app)
    }

    fn with(app: App) -> Self {
        let file = app.file.with_file_name("plan.json");
        let plan = SharedPlan::load(Some(file.clone()));
        app.community.haul(&plan);
        Self { app, plan, file }
    }

    /// Quit without a word, change something if need be, and start again.
    async fn restart(mut self, meanwhile: impl FnOnce(&Self)) -> Self {
        // This one may do nothing any more.
        self.app.community.state().session = None;
        self.app.community.wake();
        eventually("stopped", async || self.app.live().await == Value::Null).await;
        meanwhile(&self);
        self.app.restart();
        self.app.community.start();
        Self::with(self.app)
    }

    fn server(&self) -> String {
        self.app.community.account().unwrap()
    }

    fn claim(&self, id: &str, part: &str, claim: &Value) -> Claim {
        Claim {
            server: self.server(),
            id: id.into(),
            part: part.into(),
            claim: claim.as_str().unwrap().into(),
        }
    }

    /// Change the plan as the page does.
    async fn plans(&self, missions: Value) {
        self.plans_on(&self.plan.routes(), missions).await;
    }

    async fn plans_on(&self, router: &Router, missions: Value) {
        let ask = async |request: Request| {
            let answer = router.clone().oneshot(request).await.unwrap();
            assert_eq!(answer.status(), StatusCode::OK);
            let body = answer.into_body().collect().await.unwrap().to_bytes();
            serde_json::from_slice::<Value>(&body).unwrap()
        };
        let path = "/api/shared-plan";
        let before = ask(Request::get(path).body(Body::empty()).unwrap()).await;
        let body = json!({"base": before["revision"],
            "plan": {"start": "secret-start", "missions": missions}});
        let request = Request::put(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()));
        ask(request.unwrap()).await;
    }

    async fn hauls(&self) -> Value {
        self.app.act("GET", HAULS, Value::Null).await
    }

    /// Until the page is told that this was marked elsewhere.
    async fn is_told(&self, elsewhere: Value) {
        let what = format!("told {elsewhere}");
        let told = async || self.hauls().await.get("elsewhere") == Some(&elsewhere);
        eventually(&what, told).await;
    }

    /// Until the settings say that exactly this was finished when it was settled.
    async fn has_settled(&self, claim: &Claim, done: &[&str]) {
        eventually(&format!("settled {done:?}"), async || {
            let saved = settings::haul_progress(&self.app.file);
            let kept = saved.iter().find(|it| it.claim == *claim);
            let settled = kept.map(|it| it.done.pickups.iter().chain(&it.done.deliveries));
            let mut settled: Vec<_> = settled.into_iter().flatten().collect();
            let mut done = done.to_vec();
            settled.sort();
            done.sort_unstable();
            settled == done
        })
        .await;
    }

    async fn unsent(&self) -> u64 {
        self.hauls().await["unsent"].as_u64().unwrap()
    }

    async fn all_sent(&self) {
        eventually("all sent", async || self.unsent().await == 0).await;
    }

    async fn becomes(&self, state: &str) -> Value {
        eventually(state, async || self.hauls().await["state"] == state).await;
        self.hauls().await
    }

    /// Until the page has what the server had at this revision.
    async fn reads(&self, revision: u64) -> Value {
        let there = async || self.hauls().await["revision"].as_u64() >= Some(revision);
        eventually("revision", there).await;
        self.hauls().await
    }

    async fn refused(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.app.send(method, path, body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}: {answer}");
        assert!(!answer["error"].as_str().unwrap().is_empty());
        answer["code"].clone()
    }
}

fn ids(hauls: &Value) -> Vec<&str> {
    let hauls = hauls.as_array().unwrap().iter();
    hauls.map(|haul| haul["id"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn what_the_server_lists_reaches_the_page() {
    let mut odd = haul("h2", &["p1"]);
    odd["title"] = json!(" Big\u{202e} \u{7}haul ");
    odd["note"] = json!("\u{202e}");
    odd["poster"] = json!({"id": "a3", "name": " \u{7}"});
    odd["posted_at"] = json!(2_000);
    odd["reward"] = json!(5);
    odd["parts"][0]["pickups"][0]["place"]["name"] = json!("\u{7}");
    let fake = Fake::hauls(vec![haul("h1", &["p1", "p2"]), odd]).await;
    let app = App::new("hauls-list");
    app.community.start();
    let pilot = Pilot::with(app);
    let nothing = json!({"state": "signed_out", "server": null, "me": null, "manage": false,
        "revision": null, "open": [], "closed": [], "crews": false, "mine": [], "unsent": 0,
        "shared_telemetry": crate::telemetry::SHARED_TELEMETRY});
    assert_eq!(pilot.hauls().await, nothing);
    pilot.app.sign_in(&fake).await;
    let claim = fake.give(0, 1, Some("a1"));
    fake.give(0, 0, Some("a2"));
    let shown = pilot.reads(9).await;
    assert_eq!(shown["state"], "ready");
    assert_eq!(shown["me"], "a1");
    assert_eq!(shown["server"], json!(pilot.server()));
    assert_eq!(shown["manage"], true, "the owner may");
    assert_eq!(ids(&shown["open"]), ["h2", "h1"]);
    assert_eq!(shown["open"][0]["title"], "Big haul");
    assert_eq!(shown["open"][0]["poster"]["name"], "Unnamed player");
    assert_eq!(shown["open"][0]["from"][0]["name"], "arc-l1");
    assert_eq!(shown["open"][0].get("reward"), None);
    let listed = &shown["open"][1];
    assert_eq!((&listed["mine"], &listed["free"]), (&json!(1), &json!(0)));
    assert_eq!(ids(&shown["mine"]), ["h1"]);
    // Everybody sees who flies what, but the claim is the holder's.
    let parts = &shown["mine"][0]["parts"];
    assert_eq!(parts[1]["claim"], claim);
    assert_eq!(parts[0]["claim"], Value::Null);
    assert_eq!(parts[0]["holder"]["id"], "a2");
    eventually("live", async || pilot.app.live().await["hauls"] == 9).await;

    // A member needs the permission.
    for (permissions, manage) in [(json!(["invite"]), false), (json!(["manage_hauls"]), true)] {
        fake.script().account = Some(json!({"id": "a1", "name": "Mira", "role": "member",
            "rank": {"id": "r", "name": "Rank"}, "permissions": permissions}));
        later(&pilot.app).await;
        refresh(&pilot.app).await;
        assert_eq!(pilot.hauls().await["manage"], manage);
    }
}

#[tokio::test]
async fn an_older_server_is_not_asked_about_hauls() {
    let state = r#"{"type":"state","online":[],"visible":true,"party":null}"#;
    let fake = Fake::live(&format!("{state}\n")).await;
    let pilot = Pilot::new("hauls-old", &fake).await;
    eventually("live", async || pilot.app.live().await["connected"] == true).await;
    let shown = pilot.becomes("unsupported").await;
    assert_eq!(shown["open"], json!([]));
    assert_eq!(pilot.app.live().await.get("hauls"), None);
    // Whoever ticks a stop there doesn't cause anything either.
    let asked = fake.seen("/v1/hauls");
    let claim = pilot.claim("h1", "p1", &json!("c1"));
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    for _ in 0..10 {
        pilot.becomes("unsupported").await;
        sleep(A_WHILE / 10).await;
    }
    assert_eq!(fake.seen("/v1/hauls"), asked);
    // Until the community updates its server.
    {
        let mut script = fake.script();
        script.hauls.known = true;
        script.hauls.hauls = vec![haul("h1", &["p1"])];
        script.hauls.claim(0, 0, Some("a1"));
    }
    fake.greet("");
    fake.hang_up();
    fake.tell();
    fake.hang_up();
    pilot.becomes("ready").await;
    fake.has(0, 0, [false, true, false, false]).await;
}

#[tokio::test]
async fn a_server_with_neither_stream_nor_hauls_is_asked_once() {
    let fake = Fake::start().await;
    let pilot = Pilot::new("hauls-older", &fake).await;
    pilot.becomes("unsupported").await;
    let started = Instant::now();
    while started.elapsed() < ASK_EVERY * 2 {
        assert_eq!(pilot.hauls().await["state"], "unsupported");
        sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.seen(LIST), 1);
}

#[tokio::test]
async fn the_server_is_asked_only_when_there_is_something_new_and_somebody_looks() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"]), haul("h2", &["p1", "p2"])]).await;
    fake.give(0, 0, Some("a1"));
    fake.give(1, 0, Some("a1"));
    let pilot = Pilot::new("hauls-asks", &fake).await;
    eventually("live", async || pilot.app.live().await["hauls"] == 9).await;
    // Nobody looks, and nothing is flown.
    sleep(A_WHILE).await;
    assert_eq!(fake.seen("/v1/hauls"), 0);
    assert_eq!(ids(&pilot.reads(9).await["mine"]), ["h2", "h1"]);
    let asked = || {
        (
            fake.seen(LIST),
            fake.seen("/v1/hauls/h1 "),
            fake.seen("/v1/hauls/h2 "),
        )
    };
    assert_eq!(asked(), (1, 1, 1));
    for _ in 0..50 {
        pilot.hauls().await;
    }
    fake.tell();
    sleep(A_WHILE).await;
    assert_eq!(asked(), (1, 1, 1));
    // Something changes, and only that is asked for, before the page asks.
    fake.give(1, 1, Some("a2"));
    eventually("again", async || asked() == (2, 1, 2)).await;
    assert_eq!(pilot.reads(10).await["open"][0]["free"], 0);
    // A new connection with nothing new.
    fake.hang_up();
    eventually("back", async || {
        fake.opened() == 2 && fake.open_streams() == 1
    })
    .await;
    pilot.hauls().await;
    sleep(A_WHILE).await;
    assert_eq!(asked(), (2, 1, 2));
}

#[tokio::test]
async fn a_list_that_lags_behind_the_stream_is_not_asked_for_over_and_over() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    let pilot = Pilot::new("hauls-lag", &fake).await;
    pilot.reads(7).await;
    let state = json!({"type": "state", "online": [], "visible": true, "party": null, "hauls": 99});
    fake.say(&format!("{state}\n"));
    eventually("asked", async || fake.seen(LIST) == 2).await;
    for _ in 0..20 {
        pilot.hauls().await;
        sleep(A_WHILE / 20).await;
    }
    assert_eq!(fake.seen(LIST), 2);
}

#[tokio::test]
async fn without_a_live_connection_the_page_causes_few_requests() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    fake.script().live.known = false;
    let pilot = Pilot::new("hauls-few", &fake).await;
    pilot.reads(7).await;
    let started = Instant::now();
    fake.script().hauls.claim(0, 0, Some("a2"));
    assert_eq!(pilot.reads(8).await["open"][0]["free"], 0);
    while started.elapsed() < ASK_EVERY * 3 {
        pilot.hauls().await;
        sleep(Duration::from_millis(10)).await;
    }
    let most = started.elapsed().as_millis() / ASK_EVERY.as_millis() + 2;
    let asked = fake.seen(LIST);
    assert!((3..=most as usize).contains(&asked), "{asked} of {most}");
    // Nobody looks any more.
    sleep(ASK_EVERY + A_WHILE).await;
    let asked = fake.seen(LIST);
    sleep(ASK_EVERY + A_WHILE).await;
    assert_eq!(fake.seen(LIST), asked);
}

#[tokio::test]
async fn the_last_answer_is_kept_while_the_server_is_away() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    let mut pilot = Pilot::new("hauls-away", &fake).await;
    let before = pilot.reads(7).await;
    for fault in [
        Fault::Status(500, "oops"),
        Fault::Status(404, "404 page not found"),
        Fault::Status(200, "[]"),
        Fault::Busy(0),
    ] {
        fake.wrong(Some(("GET /v1/hauls", fault)));
        fake.script().hauls.revision += 1;
        fake.tell();
        let shown = pilot.becomes("unreachable").await;
        assert_eq!(shown["open"], before["open"]);
        // That says nothing about the sign-in.
        let status = pilot.app.status().await;
        let fine = (&json!("signed_in"), &Value::Null);
        assert_eq!((&status["state"], &status["message"]), fine);
        fake.wrong(None);
        let revision = fake.script().hauls.revision;
        assert_eq!(pilot.becomes("ready").await["revision"], revision);
    }
    // In memory only.
    fake.fault(Some(Fault::Status(502, "gone")));
    pilot = pilot.restart(|_| {}).await;
    let shown = pilot.becomes("unreachable").await;
    assert_eq!(
        (&shown["open"], &shown["revision"]),
        (&json!([]), &Value::Null)
    );
    fake.fault(None);
    pilot.becomes("ready").await;
}

#[tokio::test]
async fn a_silent_server_delays_nothing_else() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    let claim = fake.give(0, 0, Some("a1"));
    let pilot = Pilot::new("hauls-silent", &fake).await;
    eventually("live", async || pilot.app.live().await["hauls"] == 8).await;
    fake.fault(Some(Fault::Silent));
    let claim = pilot.claim("h1", "p1", &claim);
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    eventually("asked", async || fake.seen("/v1/hauls/h1 ") == 1).await;
    // The server takes two seconds to be given up on, which is longer than any
    // of these may take together.
    let quick = async {
        pilot.app.live().await;
        pilot.app.status().await;
        pilot.app.community.close().await;
    };
    timeout(Duration::from_secs(2), quick).await.unwrap();
    let shown = pilot.hauls().await;
    assert_ne!(shown["state"], "ready");
    assert_eq!(shown["unsent"], 1);
    // Whoever signs in next doesn't wait for what the last one has asked for.
    fake.fault(None);
    let out = json!({"everywhere": false});
    pilot.app.act("POST", "/api/community/sign-out", out).await;
    assert_eq!(pilot.hauls().await["state"], "signed_out");
}

#[tokio::test]
async fn nonsense_about_hauls_never_reaches_the_page() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    fake.give(0, 0, Some("a1"));
    let pilot = Pilot::new("hauls-wrong", &fake).await;
    let before = pilot.reads(8).await;
    let good = summary(&haul("h1", &["p1"]), &json!({"id": "a1"}));
    let board = |open: Value| json!({"epoch": "e0", "revision": 9, "open": open, "closed": []});
    let wrong = |key: &str, value: Value| {
        let mut wrong = good.clone();
        wrong[key] = value;
        board(json!([wrong]))
    };
    for wrong in [
        json!([]),
        json!({"epoch": "e0", "open": [], "closed": []}),
        json!({"epoch": "e0", "revision": 1u64 << 60, "open": [], "closed": []}),
        json!({"epoch": "e0", "revision": 9, "open": [], "closed": [good]}),
        json!({"revision": 9, "open": [], "closed": []}),
        json!({"epoch": " \u{7}", "revision": 9, "open": [], "closed": []}),
        board(json!([good, good])),
        board(json!(vec![good.clone(); OPEN_LIMIT + 1])),
        wrong("id", json!("../me")),
        wrong("version", json!(-1)),
        wrong("title", Value::Null),
        wrong("poster", json!({"id": "a b", "name": "x"})),
        wrong("from", json!([{"id": "Not A Place", "name": "x"}])),
        wrong("closed_at", json!(5)),
        wrong("outcome", json!("stolen")),
        wrong("mine", json!("all")),
    ] {
        let mut short = wrong.to_string();
        short.truncate(200);
        fake.script().hauls.says = Some(wrong);
        fake.script().hauls.revision += 1;
        fake.tell();
        let shown = pilot.becomes("unreachable").await;
        assert_eq!(shown["open"], before["open"], "{short}");
        fake.script().hauls.says = None;
        pilot.becomes("ready").await;
    }

    let wrong = |change: &dyn Fn(&mut Value)| {
        let mut wrong = haul("h1", &["p1"]);
        change(&mut wrong);
        wrong
    };
    let stop_with = |key: &'static str, value: Value| {
        wrong(&move |haul| haul["parts"][0]["pickups"][0][key] = value.clone())
    };
    for wrong in [
        haul("h2", &["p1"]),
        haul("h1", &["p1", "p1"]),
        wrong(&|haul| haul["epoch"] = Value::Null),
        wrong(&|haul| haul["epoch"] = json!("\u{202e}")),
        wrong(&|haul| haul["parts"][0]["id"] = json!("a/b")),
        wrong(&|haul| haul["parts"] = json!(vec![part("p1"); PART_LIMIT + 1])),
        wrong(&|haul| haul["parts"][0]["pickups"] = json!(vec![stop("x"); STOP_LIMIT + 1])),
        wrong(&|haul| haul["parts"][0]["holder"] = json!({"id": "", "name": "x"})),
        wrong(&|haul| haul["outcome"] = json!("delivered")),
        stop_with("place", json!({"id": "../me", "name": "x"})),
        stop_with("place", json!({"id": "x".repeat(81), "name": "x"})),
        stop_with("cargo", json!([{"commodity": "x", "amount": 0}])),
        stop_with("cargo", json!([{"commodity": "x", "amount": 100_001}])),
        stop_with("cargo", json!([{"commodity": "x", "amount": 1.5}])),
        stop_with(
            "cargo",
            json!(vec![
                json!({"commodity": "x", "amount": 1});
                ENTRY_LIMIT + 1
            ]),
        ),
        stop_with("boxes", json!([{"size": 3, "count": 1}])),
        stop_with("boxes", json!([{"size": 4, "count": 0}])),
        stop_with("done", json!("yes")),
    ] {
        fake.script().hauls.says = Some(wrong);
        let code = pilot
            .refused("GET", "/api/community/hauls/h1", Value::Null)
            .await;
        assert_eq!(code, "unreachable");
    }
    // Long text is cut, and a claim that isn't the player's is left out.
    let mut odd = haul("h1", &["p1"]);
    odd["title"] = json!("x".repeat(500));
    odd["note"] = json!("y".repeat(500));
    odd["parts"][0]["holder"] = json!({"id": "a2", "name": "z".repeat(500)});
    odd["parts"][0]["claim"] = json!("c9");
    odd["parts"][0]["pickups"][0]["cargo"][0] = json!({"commodity": "", "amount": null});
    fake.script().hauls.says = Some(odd);
    let shown = pilot
        .app
        .act("GET", "/api/community/hauls/h1", Value::Null)
        .await;
    assert_eq!(shown["title"], "x".repeat(100));
    assert_eq!(shown["note"], "y".repeat(200));
    assert_eq!(shown["parts"][0]["holder"]["name"], "z".repeat(64));
    assert_eq!(shown["parts"][0]["claim"], Value::Null);
    let cargo = &shown["parts"][0]["pickups"][0]["cargo"][0];
    assert_eq!(*cargo, json!({"commodity": "Cargo", "amount": null}));
}

#[tokio::test]
async fn what_the_player_does_with_hauls_is_passed_on_and_shown_at_once() {
    let fake = Fake::hauls(vec![haul("h1", &["p1", "p2"])]).await;
    let pilot = Pilot::new("hauls-does", &fake).await;
    pilot.reads(7).await;
    let sent = || {
        fake.script()
            .sent
            .iter()
            .rev()
            .find(|(it, _)| !it.starts_with("GET"))
            .cloned()
    };
    let claim = "/api/community/hauls/h1/parts/p2/claim";
    let act = async |method: &str, path: &str, body: Value| {
        let answer = pilot.app.act(method, path, body).await;
        // The stream has said nothing of it yet.
        (answer, pilot.hauls().await)
    };

    let (claimed, shown) = act("POST", claim, Value::Null).await;
    assert_eq!(claimed["parts"][1]["holder"]["id"], "a1");
    assert_eq!(shown["mine"][0], claimed);
    assert_eq!(
        (&shown["open"][0]["mine"], &shown["open"][0]["free"]),
        (&json!(1), &json!(1))
    );
    let current = claimed["parts"][1]["claim"].clone();

    let wrong = json!({"claim": "c999"});
    assert_eq!(pilot.refused("DELETE", claim, wrong).await, "part_taken");
    let body = json!({ "claim": current });
    let (freed, shown) = act("DELETE", claim, body.clone()).await;
    assert_eq!(freed["parts"][1]["claim"], Value::Null);
    assert_eq!(shown["mine"], json!([]));
    let path = claim.replace("/api/community", "/v1");
    assert_eq!(sent(), Some((format!("DELETE {path}"), body)));
    // An officer frees somebody else's, whoever that is.
    fake.give(0, 0, Some("a2"));
    let other = "/api/community/hauls/h1/parts/p1/claim";
    assert_eq!(
        pilot.refused("POST", other, Value::Null).await,
        "part_taken"
    );
    let before = fake.seen("DELETE");
    let wrong = json!({"claim": 5});
    assert_eq!(pilot.refused("DELETE", other, wrong).await, "bad_request");
    assert_eq!(fake.seen("DELETE"), before);
    // Without any body, as a page may well ask.
    let request = Request::delete(other)
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .unwrap();
    let answer = pilot.app.router.clone().oneshot(request).await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    assert_eq!(sent().unwrap().1, Value::Null);

    // Nothing of a mission is sent but what belongs into a haul.
    let mut stop = stop("arc-l1");
    let new = json!({"key": "key-1", "title": "Haul", "note": null, "contract": null,
        "parts": [{"pickups": [stop], "deliveries": [stop], "mine": true}]});
    let mut given = new.clone();
    stop["completed"] = json!(true);
    given["parts"][0]["pickups"][0] = stop;
    given["reward"] = json!(987_654);
    given["ship"] = json!("Secret");
    let (posted, shown) = act("POST", HAULS, given).await;
    assert_eq!(sent(), Some(("POST /v1/hauls".into(), new)));
    assert_eq!(ids(&shown["open"]), ["h2", "h1"]);
    assert_eq!(ids(&shown["mine"]), [posted["id"].as_str().unwrap()]);

    let close = "/api/community/hauls/h2/close";
    let body = json!({"outcome": "cancelled"});
    let (closed, shown) = act("PUT", close, body.clone()).await;
    assert_eq!(closed["outcome"], "cancelled");
    assert_eq!(
        (ids(&shown["open"]), ids(&shown["closed"])),
        (vec!["h1"], vec!["h2"])
    );
    assert_eq!(shown["mine"], json!([]));
    assert_eq!(
        sent(),
        Some(("PUT /v1/hauls/h2/close".into(), body.clone()))
    );
    // The page can tell these apart.
    let gone = "/api/community/hauls/h9/close";
    assert_eq!(pilot.refused("PUT", gone, body.clone()).await, "not_found");
    assert_eq!(
        pilot.refused("PUT", close, body.clone()).await,
        "haul_closed"
    );
    fake.wrong(Some(("/close", Fault::Status(502, "bad gateway"))));
    assert_eq!(
        pilot.refused("PUT", close, body.clone()).await,
        "unreachable"
    );
    fake.wrong(Some(("/close", Fault::Busy(5))));
    assert_eq!(
        pilot.refused("PUT", close, body.clone()).await,
        "rate_limited"
    );
    let out = json!({"everywhere": false});
    pilot.app.act("POST", "/api/community/sign-out", out).await;
    assert_eq!(pilot.refused("PUT", close, body).await, "signed_out");
}

#[tokio::test]
async fn wrong_requests_about_hauls_go_nowhere() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    let pilot = Pilot::new("hauls-nowhere", &fake).await;
    let asked = fake.seen("/v1/hauls");
    let outcome = json!({"outcome": "cancelled"});
    for id in ["..%2Fme", "a%3Fb", "%2e%2e", &"a".repeat(65)] {
        for (method, path, body) in [
            ("GET", format!("{HAULS}/{id}"), Value::Null),
            ("PUT", format!("{HAULS}/{id}/close"), outcome.clone()),
            ("POST", format!("{HAULS}/h1/parts/{id}/claim"), Value::Null),
            ("DELETE", format!("{HAULS}/{id}/parts/p1/claim"), json!({})),
        ] {
            assert_eq!(pilot.refused(method, &path, body).await, "not_found");
        }
    }
    let claim = format!("{HAULS}/h1/parts/p1/claim");
    pilot
        .refused("DELETE", &claim, json!({"claim": "../me"}))
        .await;
    let new = |title: String| json!({"key": "k", "title": title, "note": null, "contract": null, "parts": []});
    for (method, path, body) in [
        (
            "PUT",
            format!("{HAULS}/h1/close"),
            json!({"outcome": "stolen"}),
        ),
        ("POST", HAULS.into(), json!({"title": "x"})),
        ("POST", HAULS.into(), new("x".repeat(256 * 1024))),
    ] {
        let (status, _) = pilot.app.send(method, &path, body).await;
        assert!(status.is_client_error(), "{path}: {status}");
    }
    assert_eq!(fake.seen("/v1/hauls"), asked);
    // Too much for the server, but the page could send it.
    let long = new("x".repeat(200 * 1024));
    assert_eq!(pilot.refused("POST", HAULS, long).await, "bad_request");
    assert_eq!(fake.seen("/v1/hauls"), asked);
    // More than other requests may have.
    pilot
        .app
        .act("POST", HAULS, new("x".repeat(100 * 1024)))
        .await;
}

#[tokio::test]
async fn the_page_learns_what_became_of_the_parts_in_the_plan() {
    let hauls = vec![
        haul("h1", &["p1"]),
        haul("h2", &["p1"]),
        haul("h3", &["p1"]),
        haul("h4", &["p1"]),
    ];
    let fake = Fake::hauls(hauls).await;
    let claims: Vec<_> = (0..4).map(|at| fake.give(at, 0, Some("a1"))).collect();
    let pilot = Pilot::new("hauls-became", &fake).await;
    let claims = claims.iter().zip(["h1", "h2", "h3", "h4"]);
    let missions = claims.map(|(claim, id)| mission(&pilot.claim(id, "p1", claim), &[]));
    let missions: Vec<Value> = missions.collect();
    pilot.plans(json!(missions)).await;
    assert_eq!(pilot.reads(11).await["mine"].as_array().unwrap().len(), 4);
    // Freed, closed, and gone altogether.
    fake.give(1, 0, None);
    {
        let mut script = fake.script();
        script.hauls.hauls[2]["closed_at"] = json!(5);
        script.hauls.hauls[2]["outcome"] = json!("cancelled");
        script.hauls.raise(2);
        script.hauls.hauls.truncate(3);
        script.hauls.revision += 1;
    }
    fake.tell();
    let shown = pilot.reads(14).await;
    assert_eq!(ids(&shown["mine"]), ["h3", "h1"]);
    assert_eq!(shown["mine"][0]["outcome"], "cancelled");
    let asked = fake.seen("/v1/hauls");
    for _ in 0..20 {
        pilot.hauls().await;
        sleep(A_WHILE / 20).await;
    }
    assert_eq!(fake.seen("/v1/hauls"), asked);
    // Without the mission, a closed haul is of no interest.
    pilot.plans(json!([])).await;
    assert_eq!(ids(&pilot.hauls().await["mine"]), ["h1"]);
}

#[tokio::test]
async fn an_older_answer_does_not_undo_what_the_player_has_just_done() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    let pilot = Pilot::new("hauls-late", &fake).await;
    pilot.reads(7).await;
    let old = {
        let mut script = fake.script();
        script.hauls.revision = 8;
        let open = [summary(&script.hauls.hauls[0], &json!({"id": "a1"}))];
        json!({"epoch": "e0", "revision": 8, "open": open, "closed": []})
    };
    // The list is on its way while the player claims a part.
    let hold = Arc::new(Notify::new());
    fake.script().hold = Some(hold.clone());
    fake.tell();
    eventually("asked", async || fake.seen(LIST) == 2).await;
    fake.script().hold = None;
    let claim = format!("{HAULS}/h1/parts/p1/claim");
    let claimed = pilot.app.act("POST", &claim, Value::Null).await;
    fake.script().hauls.says_once = Some(old);
    let shows_it = async || {
        let shown = pilot.app.community.shown();
        assert_eq!(shown["mine"], json!([claimed]));
        assert_eq!(shown["open"][0]["mine"], 1);
        shown["revision"].as_u64()
    };
    shows_it().await;
    // What is asked for after that has to wait.
    let next = Arc::new(Notify::new());
    fake.script().hold = Some(next.clone());
    // Said again in case the request wasn't waiting for it yet.
    eventually("the old list", async || {
        hold.notify_waiters();
        shows_it().await >= Some(8)
    })
    .await;
    // And then once more, as the player has changed something since.
    fake.script().hold = None;
    eventually("the new list", async || {
        next.notify_waiters();
        shows_it().await == Some(9)
    })
    .await;
    assert_eq!(fake.seen(LIST), 3);
    // Nor does the haul itself, as it was before.
    fake.script().hauls.says_once = Some(haul("h1", &["p1"]));
    let path = format!("{HAULS}/h1");
    let before = pilot.app.act("GET", &path, Value::Null).await;
    assert_eq!(before["version"], 1);
    shows_it().await;
}

// What the player has done.

async fn flying(name: &str, done: &[&str]) -> (Fake, Pilot, Claim) {
    let fake = Fake::hauls(vec![haul("h1", &["p1", "p2"])]).await;
    let claim = fake.give(0, 0, Some("a1"));
    let pilot = Pilot::new(name, &fake).await;
    let claim = pilot.claim("h1", "p1", &claim);
    pilot.plans(json!([mission(&claim, done)])).await;
    (fake, pilot, claim)
}

#[tokio::test]
async fn a_stop_ticked_anywhere_is_sent_once_with_nothing_else() {
    let (fake, pilot, claim) = flying("progress-tick", &[]).await;
    sleep(A_WHILE).await;
    assert_eq!(fake.seen("/v1/hauls"), 0, "nothing has been done yet");
    // On a phone, while no page is open.
    let catalog = Arc::new(Catalog::load().unwrap());
    let telemetry = TelemetryService::disconnected();
    let feedback = Feedback::with(catalog.clone(), &pilot.plan, &pilot.app.community, || None);
    let board = Board::new(&telemetry, &pilot.app.community);
    let phone = crate::mobile_app(catalog, telemetry, &pilot.plan, &board, &feedback);
    pilot
        .plans_on(&phone, json!([mission(&claim, &["everus"])]))
        .await;
    fake.has(0, 0, [false, true, false, false]).await;
    // Version 2 is what the haul was when the part was claimed.
    let first = json!({"claim": claim.claim, "version": 2, "pickups": [false, true],
        "deliveries": [false, false]});
    assert_eq!(fake.progress(), vec![first]);
    pilot.all_sent().await;
    // Other changes to the plan are none of the server's business.
    let other = json!({"id": "x", "title": "Other", "pickups": [], "deliveries": []});
    pilot
        .plans(json!([other, mission(&claim, &["everus"])]))
        .await;
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), 1);

    pilot
        .plans(json!([mission(&claim, &["everus", "arc-l1", "baijini"])]))
        .await;
    fake.has(0, 0, [true, true, false, true]).await;
    // A mistake can be undone.
    pilot
        .plans(json!([mission(&claim, &["everus", "arc-l1"])]))
        .await;
    fake.has(0, 0, [true, true, false, false]).await;
    pilot.all_sent().await;
    assert_eq!(fake.progress().len(), 3);
    let script = fake.script();
    let all = format!("{:?}{:?}", script.sent, script.seen);
    for private in ["Secret", "secret-start", "987654"] {
        assert!(!all.contains(private), "{private}");
    }
}

#[tokio::test]
async fn progress_is_sent_at_a_pace_the_server_likes() {
    let (fake, pilot, claim) = flying("progress-pace", &[]).await;
    let started = Instant::now();
    for round in 0..40 {
        let done: &[&str] = if round % 2 == 0 { &["everus"] } else { &[] };
        pilot.plans(json!([mission(&claim, done)])).await;
        sleep(Duration::from_millis(10)).await;
    }
    pilot.plans(json!([mission(&claim, &["arc-l1"])])).await;
    fake.has(0, 0, [true, false, false, false]).await;
    pilot.all_sent().await;
    let most = started.elapsed().as_millis() / progress::REPORT_EVERY.as_millis() + 1;
    assert!(fake.progress().len() <= most as usize);
}

#[tokio::test]
async fn a_mission_that_is_not_there_undoes_nothing() {
    let (fake, pilot, claim) = flying("progress-missing", &["everus", "arc-l1"]).await;
    fake.has(0, 0, [true, true, false, false]).await;
    pilot.all_sent().await;
    let sent = fake.progress().len();
    let whole = mission(&claim, &["everus", "arc-l1"]);
    let mut without_stops = whole.clone();
    without_stops["pickups"] = json!([]);
    let mut without_lists = whole.clone();
    without_lists.as_object_mut().unwrap().remove("pickups");
    let mut elsewhere = whole.clone();
    elsewhere["pickups"][0]["location"] = json!("new-babbage");
    elsewhere["pickups"][1] = json!("?");
    for missions in [
        json!([]),
        json!(null),
        json!([whole]),
        json!([without_stops]),
        json!([without_lists]),
        json!([elsewhere]),
        json!([mission(&claim, &["arc-l1", "everus"])]),
        json!([]),
        // Back as it was some time ago, as from a phone that was offline.
        json!([mission(&claim, &[])]),
    ] {
        pilot.plans(missions).await;
        sleep(A_WHILE / 2).await;
        assert_eq!(pilot.unsent().await, 0);
    }
    assert_eq!(fake.progress().len(), sent);
    assert_eq!(fake.done(0, 0), [true, true, false, false]);
    // A stop that is missing doesn't keep the others from being sent.
    without_stops["deliveries"][0]["completed"] = json!(true);
    pilot.plans(json!([without_stops])).await;
    fake.has(0, 0, [true, true, true, false]).await;
}

#[tokio::test]
async fn a_part_in_several_trips_is_done_when_all_of_them_are() {
    let (fake, pilot, claim) = flying("progress-trips", &[]).await;
    let trips =
        |first: &[&str], second: &[&str]| json!([mission(&claim, first), mission(&claim, second)]);
    pilot.plans(trips(&["everus", "lorville"], &[])).await;
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), 0);
    pilot
        .plans(trips(&["everus", "lorville"], &["everus"]))
        .await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    let sent = fake.progress().len();
    pilot
        .plans(trips(&["everus"], &["everus", "lorville"]))
        .await;
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), sent);
}

#[tokio::test]
async fn only_missions_of_this_account_and_community_are_sent() {
    let (fake, pilot, claim) = flying("progress-others", &[]).await;
    let mut other = claim.clone();
    other.server = "x".repeat(43);
    let mut wrong = claim.clone();
    wrong.id = "../me".into();
    let mut half = mission(&claim, &["everus"]);
    half["haul"].as_object_mut().unwrap().remove("claim");
    let missions = json!([
        mission(&other, &["everus"]), mission(&wrong, &["everus"]), half, null, 5,
        {"haul": "h1", "pickups": 7}
    ]);
    pilot.plans(missions).await;
    sleep(A_WHILE).await;
    assert_eq!(pilot.unsent().await, 0);
    assert_eq!(fake.progress().len(), 0);
}

#[tokio::test]
async fn what_is_ticked_offline_is_sent_later_even_after_a_restart() {
    let (fake, pilot, claim) = flying("progress-offline", &["everus"]).await;
    pilot.all_sent().await;
    fake.fault(Some(Fault::Status(502, "gone")));
    fake.hang_up();
    pilot.plans(json!([mission(&claim, &["arc-l1"])])).await;
    eventually("tried", async || fake.seen("/v1/hauls/h1 ") >= 4).await;
    assert_eq!(pilot.unsent().await, 1);
    assert_eq!(pilot.app.status().await["state"], "signed_in");
    // Both the stop that was ticked and the one that was undone.
    let pilot = pilot.restart(|_| {}).await;
    eventually("known", async || pilot.unsent().await == 1).await;
    fake.fault(None);
    fake.has(0, 0, [true, false, false, false]).await;
    pilot.all_sent().await;
}

#[tokio::test]
async fn an_old_plan_does_not_undo_what_the_server_knows() {
    let (fake, pilot, claim) = flying("progress-old", &[]).await;
    let old = fs::read(&pilot.file).unwrap();
    pilot
        .plans(json!([mission(&claim, &["everus", "arc-l1"])]))
        .await;
    fake.has(0, 0, [true, true, false, false]).await;
    pilot.all_sent().await;
    let settled = || settings::haul_progress(&pilot.app.file).len();
    eventually("saved", async || settled() == 1).await;
    let sent = fake.progress().len();
    // The file comes from a backup.
    let pilot = pilot.restart(|it| fs::write(&it.file, &old).unwrap()).await;
    pilot.becomes("ready").await;
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), sent);
    // What is ticked in it from now on counts, and leaves the rest alone.
    pilot.plans(json!([mission(&claim, &["lorville"])])).await;
    fake.has(0, 0, [true, true, true, false]).await;
    pilot.plans(json!([mission(&claim, &[])])).await;
    fake.has(0, 0, [true, true, false, false]).await;
}

#[tokio::test]
async fn what_another_computer_of_the_player_has_sent_is_left_alone() {
    let (fake, pilot, claim) = flying("progress-two", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    {
        let mut script = fake.script();
        script.hauls.hauls[0]["parts"][0]["pickups"][0]["done"] = json!(true);
        script.hauls.hauls[0]["parts"][0]["pickups"][1]["done"] = json!(false);
        script.hauls.raise(0);
    }
    pilot
        .plans(json!([mission(&claim, &["everus", "baijini"])]))
        .await;
    fake.has(0, 0, [true, false, false, true]).await;
}

#[tokio::test]
async fn an_old_claim_never_touches_a_new_one() {
    let (fake, pilot, old) = flying("progress-reclaimed", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    // Freed while the player is offline, and claimed by somebody else.
    fake.fault(Some(Fault::Status(502, "gone")));
    fake.hang_up();
    pilot
        .plans(json!([mission(&old, &["everus", "arc-l1"])]))
        .await;
    assert_eq!(pilot.unsent().await, 1);
    fake.script().hauls.claim(0, 0, Some("a2"));
    fake.tell();
    fake.fault(None);
    pilot.all_sent().await;
    // The same player again, but the mission is still from the last time.
    let new = pilot.claim("h1", "p1", &fake.give(0, 0, Some("a1")));
    pilot
        .plans(json!([mission(&old, &["everus", "lorville"])]))
        .await;
    sleep(A_WHILE).await;
    assert_eq!(fake.done(0, 0), [false; 4]);
    assert_eq!(fake.progress().len(), 1);
    // The new mission counts from its beginning, next to the old one.
    pilot
        .plans(json!([
            mission(&old, &["everus"]),
            mission(&new, &["arc-l1"])
        ]))
        .await;
    fake.has(0, 0, [true, false, false, false]).await;
    assert_eq!(fake.progress().last().unwrap()["claim"], json!(new.claim));
}

#[tokio::test]
async fn a_claim_that_is_over_is_given_up() {
    for (status, code) in [
        (409, "part_taken"),
        (409, "haul_closed"),
        (404, "not_found"),
    ] {
        let (fake, pilot, claim) = flying(&format!("progress-{code}"), &[]).await;
        eventually("live", async || pilot.app.live().await["hauls"] == 8).await;
        let body = match code {
            "part_taken" => r#"{"error": "part_taken", "message": "No."}"#,
            "haul_closed" => r#"{"error": "haul_closed", "message": "No."}"#,
            _ => r#"{"error": "not_found", "message": "No."}"#,
        };
        // Freed just between the question and the progress.
        fake.wrong(Some((PROGRESS, Fault::Status(status, body))));
        pilot.plans(json!([mission(&claim, &["everus"])])).await;
        eventually("sent", async || fake.seen(PROGRESS) == 1).await;
        pilot.all_sent().await;
        fake.wrong(None);
        pilot
            .plans(json!([mission(&claim, &["everus", "arc-l1"])]))
            .await;
        fake.hang_up();
        sleep(A_WHILE).await;
        assert_eq!(fake.seen(PROGRESS), 1, "{code}");
    }
    // A haul that has been closed isn't even tried.
    let (fake, pilot, claim) = flying("progress-closed", &[]).await;
    {
        let mut script = fake.script();
        script.hauls.hauls[0]["closed_at"] = json!(5);
        script.hauls.hauls[0]["outcome"] = json!("cancelled");
        script.hauls.raise(0);
    }
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    pilot.all_sent().await;
    assert_eq!(fake.seen(PROGRESS), 0);
}

#[tokio::test]
async fn what_the_server_refuses_is_not_sent_over_and_over() {
    let (fake, pilot, claim) = flying("progress-refused", &[]).await;
    let refused = r#"{"error": "bad_request", "message": "No."}"#;
    fake.wrong(Some((PROGRESS, Fault::Status(400, refused))));
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    eventually("sent", async || fake.seen(PROGRESS) == 1).await;
    sleep(A_WHILE).await;
    assert_eq!(fake.seen(PROGRESS), 1);
    assert_eq!(pilot.unsent().await, 1, "the player should know");
    fake.wrong(None);
    pilot.plans(json!([mission(&claim, &["arc-l1"])])).await;
    fake.has(0, 0, [true, false, false, false]).await;
}

#[tokio::test]
async fn a_failure_is_tried_again_and_a_server_that_wants_rest_gets_it() {
    let (fake, pilot, claim) = flying("progress-again", &[]).await;
    eventually("live", async || pilot.app.live().await["hauls"] == 8).await;
    let closed = r#"{"error": "signed_out", "message": "x"}"#;
    let mut done = vec!["everus"];
    for (fault, next) in [
        (Fault::Status(500, "oops"), "arc-l1"),
        (Fault::Status(401, closed), "lorville"),
        (Fault::Status(200, "{}"), ""),
    ] {
        fake.wrong(Some((PROGRESS, fault)));
        let tried = fake.seen(PROGRESS);
        pilot.plans(json!([mission(&claim, &done)])).await;
        eventually("tried", async || fake.seen(PROGRESS) >= tried + 3).await;
        assert_eq!(pilot.unsent().await, 1);
        assert_eq!(pilot.app.status().await["state"], "signed_in");
        fake.wrong(None);
        pilot.all_sent().await;
        done.push(next);
    }
    assert_eq!(fake.done(0, 0), [true, true, true, false]);

    fake.wrong(Some((PROGRESS, Fault::Busy(300))));
    let tried = fake.seen(PROGRESS);
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    eventually("tried", async || fake.seen(PROGRESS) == tried + 1).await;
    fake.wrong(None);
    sleep(A_WHILE).await;
    assert_eq!(fake.seen(PROGRESS), tried + 1);
    // A new connection may be to a server that has started anew.
    fake.hang_up();
    fake.has(0, 0, [false, true, false, false]).await;
}

#[tokio::test]
async fn unsent_progress_waits_for_the_account_it_belongs_to() {
    let (fake, pilot, claim) = flying("progress-account", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    fake.wrong(Some(("/v1/hauls/h1", Fault::Status(500, "oops"))));
    pilot.plans(json!([mission(&claim, &["arc-l1"])])).await;
    assert_eq!(pilot.unsent().await, 1);
    let out = json!({"everywhere": false});
    let sign_out = async || {
        pilot
            .app
            .act("POST", "/api/community/sign-out", out.clone())
            .await;
        pilot.app.act("DELETE", "/api/community", Value::Null).await;
    };
    sign_out().await;
    assert_eq!(pilot.unsent().await, 0);
    fake.wrong(None);

    // Somebody else there, and the same ID in another community.
    let elsewhere = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    elsewhere.script().hauls.claims = 0;
    elsewhere.give(0, 0, Some("a1"));
    fake.script().account = Some(json!({"id": "a2", "name": "Bo", "role": "member"}));
    let sent = fake.progress().len();
    for server in [&fake, &elsewhere] {
        pilot.app.sign_in(server).await;
        let shown = pilot.becomes("ready").await;
        assert_eq!(shown["unsent"], 0);
        assert_eq!(
            shown["me"],
            if server.address == fake.address {
                "a2"
            } else {
                "a1"
            }
        );
        sleep(A_WHILE).await;
        sign_out().await;
        assert_eq!(pilot.hauls().await["open"], json!([]));
    }
    assert_eq!(fake.progress().len(), sent);
    assert_eq!(elsewhere.progress().len(), 0);

    fake.script().account = None;
    pilot.app.sign_in(&fake).await;
    fake.has(0, 0, [true, false, false, false]).await;
    pilot.all_sent().await;
}

#[tokio::test]
async fn the_last_stop_closes_the_haul_and_that_is_the_end_of_it() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    let claim = fake.give(0, 0, Some("a1"));
    let pilot = Pilot::new("progress-last", &fake).await;
    let claim = pilot.claim("h1", "p1", &claim);
    let all = ["everus", "arc-l1", "lorville", "baijini"];
    pilot.plans(json!([mission(&claim, &all)])).await;
    fake.has(0, 0, [true; 4]).await;
    pilot.all_sent().await;
    fake.tell();
    let shown = pilot.reads(9).await;
    assert_eq!(
        (ids(&shown["open"]).len(), ids(&shown["closed"])),
        (0, vec!["h1"])
    );
    assert_eq!(shown["mine"][0]["outcome"], "delivered");
    // Too late to undo it.
    pilot.plans(json!([mission(&claim, &[])])).await;
    pilot.all_sent().await;
    assert_eq!(fake.progress().len(), 1);
}

#[tokio::test]
async fn a_last_stop_whose_answer_got_lost_is_settled() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    let claim = fake.give(0, 0, Some("a1"));
    let pilot = Pilot::new("progress-lost", &fake).await;
    let claim = pilot.claim("h1", "p1", &claim);
    let all = ["everus", "arc-l1", "lorville", "baijini"];
    fake.wrong(Some((PROGRESS, Fault::Status(502, "gone"))));
    pilot.plans(json!([mission(&claim, &all)])).await;
    eventually("tried", async || fake.seen(PROGRESS) > 0).await;
    {
        // It got there all the same.
        let mut script = fake.script();
        for key in STOPS {
            for stop in script.hauls.hauls[0]["parts"][0][key]
                .as_array_mut()
                .unwrap()
            {
                stop["done"] = json!(true);
            }
        }
        script.hauls.hauls[0]["closed_at"] = json!(5);
        script.hauls.hauls[0]["outcome"] = json!("delivered");
        script.hauls.raise(0);
    }
    fake.wrong(None);
    pilot.all_sent().await;
    let saved = async || settings::haul_progress(&pilot.app.file).len() == 1;
    eventually("saved", saved).await;
}

#[tokio::test]
async fn a_server_without_hauls_is_never_told_of_their_permission() {
    let state = r#"{"type":"state","online":[],"visible":true,"party":null}"#;
    let old = Fake::live(&format!("{state}\n")).await;
    let new = Fake::hauls(Vec::new()).await;
    let rank = json!({"name": "Scout", "permissions": ["invite", "manage_hauls"]});
    for (fake, expected) in [
        (&old, json!(["invite"])),
        (&new, json!(["invite", "manage_hauls"])),
    ] {
        let name = format!("hauls-rank-{}", expected.as_array().unwrap().len());
        let pilot = Pilot::new(&name, fake).await;
        eventually("live", async || pilot.app.live().await["connected"] == true).await;
        for (method, path) in [
            ("POST", "/api/community/ranks"),
            ("PUT", "/api/community/ranks/r1"),
        ] {
            let saved = pilot.app.act(method, path, rank.clone()).await;
            assert_eq!(saved["asked"]["permissions"], expected);
        }
    }
}

#[tokio::test]
async fn a_haul_as_large_as_the_server_takes_fits() {
    let long = |letter: &str| letter.repeat(80);
    let stop = |number: usize| {
        let place = json!({"id": format!("{number:0>80}"), "name": long("p")});
        let cargo = vec![json!({"commodity": long("c"), "amount": 100_000}); 2];
        json!({"place": place, "cargo": cargo, "boxes": [], "done": false})
    };
    let mut large = haul("h1", &[]);
    let parts = (0..50).map(|number| {
        let stops: Vec<_> = (0..4).map(stop).collect();
        json!({"id": format!("p{number}"), "holder": {"id": "a1", "name": "Mira"},
            "claim": "c".repeat(64), "pickups": stops, "deliveries": stops})
    });
    large["parts"] = parts.collect();
    assert!(large.to_string().len() > 128 * 1024);
    let mut hauls = vec![large.clone()];
    hauls.extend((1..200).map(|number| {
        let mut other = haul(&format!("o{number}"), &["p1"]);
        other["title"] = json!("t".repeat(100));
        other
    }));
    let fake = Fake::hauls(hauls).await;
    let pilot = Pilot::new("hauls-large", &fake).await;
    let shown = pilot.reads(7).await;
    assert_eq!(shown["open"].as_array().unwrap().len(), 200);
    // The page has no use for the epoch.
    large.as_object_mut().unwrap().remove("epoch");
    assert_eq!(shown["mine"], json!([large]));
}

// What the plan alone can't tell.

/// Until the settings have this many parts that have left the plan.
async fn remembers(pilot: &Pilot, count: usize) {
    eventually("remembered", async || {
        let saved = settings::haul_progress(&pilot.app.file);
        saved.iter().filter(|it| it.left.is_some()).count() == count
    })
    .await;
}

#[tokio::test]
async fn the_last_stop_is_sent_even_if_the_mission_is_removed_at_once() {
    let (fake, pilot, claim) = flying("left-at-once", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot
        .plans(json!([mission(&claim, &["everus", "lorville"])]))
        .await;
    pilot.plans(json!([])).await;
    fake.has(0, 0, [false, true, true, false]).await;
    pilot.all_sent().await;
    // And then it is forgotten.
    eventually("forgotten", async || {
        settings::haul_progress(&pilot.app.file).is_empty()
    })
    .await;
    let sent = fake.progress().len();
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), sent);
}

#[tokio::test]
async fn a_removed_mission_is_reported_after_a_restart() {
    let (fake, pilot, claim) = flying("left-restart", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    fake.wrong(Some(("/v1/hauls/h1", Fault::Status(503, "gone"))));
    pilot.plans(json!([mission(&claim, &["arc-l1"])])).await;
    pilot.plans(json!([])).await;
    assert_eq!(pilot.unsent().await, 1, "the player should know");
    remembers(&pilot, 1).await;
    let pilot = pilot.restart(|_| {}).await;
    eventually("known", async || pilot.unsent().await == 1).await;
    fake.wrong(None);
    fake.has(0, 0, [true, false, false, false]).await;
    pilot.all_sent().await;
    remembers(&pilot, 0).await;
}

#[tokio::test]
async fn quitting_saves_what_a_removed_mission_still_has_to_tell() {
    let (_fake, pilot, claim) = flying("left-quit", &[]).await;
    let out = json!({"everywhere": false});
    pilot.app.act("POST", "/api/community/sign-out", out).await;
    // It can't be saved when it happens.
    let file = &pilot.app.file;
    let before = std::fs::read(file).unwrap();
    std::fs::write(file, "{").unwrap();
    pilot.plans(json!([mission(&claim, &["arc-l1"])])).await;
    pilot.plans(json!([])).await;
    sleep(A_WHILE).await;
    std::fs::write(file, before).unwrap();
    pilot.app.community.close().await;
    let saved = settings::haul_progress(file);
    assert_eq!(saved.len(), 1);
    assert!(saved[0].left.is_some());
}

#[tokio::test]
async fn a_mission_that_comes_back_counts_again() {
    let (fake, pilot, claim) = flying("left-back", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    fake.wrong(Some(("/v1/hauls/h1", Fault::Status(503, "gone"))));
    let undone = json!([mission(&claim, &["arc-l1"])]);
    pilot.plans(undone.clone()).await;
    pilot.plans(json!([])).await;
    remembers(&pilot, 1).await;
    pilot.plans(undone).await;
    remembers(&pilot, 0).await;
    assert_eq!(pilot.unsent().await, 1);
    fake.wrong(None);
    fake.has(0, 0, [true, false, false, false]).await;
    pilot
        .plans(json!([mission(&claim, &["arc-l1", "baijini"])]))
        .await;
    fake.has(0, 0, [true, false, false, true]).await;
}

#[tokio::test]
async fn a_part_given_back_ends_what_was_left() {
    for removed in [true, false] {
        let (fake, pilot, claim) = flying(&format!("left-freed-{removed}"), &[]).await;
        // So the server can't be asked who has it now.
        fake.wrong(Some(("GET /v1/hauls/h1", Fault::Status(503, "gone"))));
        pilot.plans(json!([mission(&claim, &["arc-l1"])])).await;
        if removed {
            pilot.plans(json!([])).await;
        }
        assert_eq!(pilot.unsent().await, 1);
        let path = format!("{HAULS}/h1/parts/p1/claim");
        let body = json!({"claim": claim.claim});
        pilot.app.act("DELETE", &path, body).await;
        assert_eq!(pilot.unsent().await, 0);
        remembers(&pilot, 0).await;
        fake.wrong(None);
        sleep(A_WHILE).await;
        assert_eq!(fake.progress().len(), 0);
    }
}

#[tokio::test]
async fn an_account_deleted_ends_what_was_left() {
    let (fake, pilot, claim) = flying("left-deleted", &[]).await;
    fake.wrong(Some((PROGRESS, Fault::Status(503, "gone"))));
    pilot.plans(json!([mission(&claim, &["arc-l1"])])).await;
    pilot.plans(json!([])).await;
    remembers(&pilot, 1).await;
    let path = "/api/community/account";
    pilot.app.act("DELETE", path, Value::Null).await;
    remembers(&pilot, 0).await;
}

#[tokio::test]
async fn a_server_restored_from_a_backup_gets_everything_again() {
    for restart in [false, true] {
        let name = format!("progress-restored-{restart}");
        let (fake, pilot, claim) = flying(&name, &["everus"]).await;
        fake.has(0, 0, [false, true, false, false]).await;
        pilot.all_sent().await;
        // Another computer of the player has done this one.
        fake.script().hauls.hauls[0]["parts"][0]["pickups"][0]["done"] = json!(true);
        let backup = fake.script().hauls.hauls.clone();
        let more = json!([mission(&claim, &["everus", "lorville"])]);
        pilot.plans(more).await;
        fake.has(0, 0, [true, true, true, false]).await;
        pilot.all_sent().await;
        remembers(&pilot, 0).await;
        let settled = || {
            let saved = settings::haul_progress(&pilot.app.file);
            saved
                .iter()
                .any(|it| it.done.deliveries.contains("lorville"))
        };
        eventually("saved", async || settled()).await;
        let restore = || fake.restore(backup);
        // Neither the plan changes nor does anybody look at the hauls.
        let _pilot = if restart {
            pilot.restart(|_| restore()).await
        } else {
            restore();
            fake.hang_up();
            pilot
        };
        fake.has(0, 0, [true, true, true, false]).await;
    }
}

#[tokio::test]
async fn every_part_is_sent_again_after_each_restore() {
    // Sending one part raises the version of its haul, and so do others.
    for (number, (last, others, restart)) in [
        (0, false, false),
        (1, false, false),
        (1, true, false),
        (0, false, true),
        (1, true, true),
    ]
    .into_iter()
    .enumerate()
    {
        let hauls = vec![haul("h1", &["p1", "p2", "p3"]), haul("h2", &["p1"])];
        let fake = Fake::hauls(hauls).await;
        let claims = [(0, 0), (0, 1), (1, 0)].map(|(haul, part)| fake.give(haul, part, Some("a1")));
        let mut pilot = Pilot::new(&format!("restored-parts-{number}"), &fake).await;
        let claims = [
            pilot.claim("h1", "p1", &claims[0]),
            pilot.claim("h1", "p2", &claims[1]),
            pilot.claim("h2", "p1", &claims[2]),
        ];
        let backup = fake.script().hauls.hauls.clone();
        let plan = |done: [&[&str]; 3]| {
            let missions = claims.iter().zip(done);
            json!(
                missions
                    .map(|(claim, done)| mission(claim, done))
                    .collect::<Vec<_>>()
            )
        };
        let mut done: [&[&str]; 3] = [&["everus"], &["everus"], &["everus"]];
        done[last] = &[];
        pilot.plans(plan(done)).await;
        fake.has(0, 1 - last, [false, true, false, false]).await;
        pilot.all_sent().await;
        done[last] = &["everus"];
        pilot.plans(plan(done)).await;
        let all_there = async || {
            for (haul, part) in [(0, 0), (0, 1), (1, 0)] {
                fake.has(haul, part, [false, true, false, false]).await;
            }
        };
        all_there().await;
        pilot.all_sent().await;
        eventually("saved", async || {
            let saved = settings::haul_progress(&pilot.app.file);
            saved.iter().filter(|it| it.done.pickups.len() == 1).count() == 3
        })
        .await;
        let restore = || {
            let mut backup = backup.clone();
            if others {
                backup[0]["version"] = json!(100);
            }
            fake.restore(backup);
        };
        if restart {
            pilot = pilot.restart(|_| restore()).await;
        } else {
            restore();
            fake.hang_up();
        }
        all_there().await;
        // And once more.
        restore();
        fake.hang_up();
        all_there().await;
        pilot.all_sent().await;
        assert!(!pilot.hauls().await.to_string().contains("epoch"));
    }
}

#[tokio::test]
async fn a_removed_mission_is_still_reported_after_a_restore() {
    let (fake, pilot, claim) = flying("restored-left", &["everus"]).await;
    let backup = fake.script().hauls.hauls.clone();
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    fake.wrong(Some((PROGRESS, Fault::Status(503, "gone"))));
    pilot
        .plans(json!([mission(&claim, &["everus", "lorville"])]))
        .await;
    pilot.plans(json!([])).await;
    remembers(&pilot, 1).await;
    let mut backup = backup;
    for stop in backup[0]["parts"][0]["pickups"].as_array_mut().unwrap() {
        stop["done"] = json!(false);
    }
    fake.restore(backup);
    fake.hang_up();
    // The first try after that fails as well.
    let back = settings::haul_progress;
    eventually("tried", async || {
        back(&pilot.app.file).iter().any(|it| it.epoch == "e1")
    })
    .await;
    assert_eq!(pilot.unsent().await, 1);
    fake.wrong(None);
    fake.has(0, 0, [false, true, true, false]).await;
    pilot.all_sent().await;
}

#[tokio::test]
async fn a_restore_that_the_page_notices_first_counts_as_well() {
    let (fake, pilot, _claim) = flying("restored-page", &["everus"]).await;
    let backup = {
        let mut backup = fake.script().hauls.hauls.clone();
        for stop in backup[0]["parts"][0]["pickups"].as_array_mut().unwrap() {
            stop["done"] = json!(false);
        }
        backup
    };
    fake.has(0, 0, [false, true, false, false]).await;
    // Without a look at the list, which the page would then go on asking for.
    eventually("saved", async || {
        let saved = settings::haul_progress(&pilot.app.file);
        saved.iter().any(|it| it.done.pickups.len() == 1)
    })
    .await;
    eventually("live", async || pilot.app.live().await["hauls"] == 8).await;
    // The live connection says nothing of it.
    fake.restore(backup);
    let path = format!("{HAULS}/h1");
    let shown = pilot.app.act("GET", &path, Value::Null).await;
    assert_eq!(shown.get("epoch"), None);
    fake.has_without_news(0, 0, [false, true, false, false])
        .await;
}

#[tokio::test]
async fn a_haul_that_was_gone_is_back_after_a_restore() {
    for done in [&[] as &[&str], &["everus"]] {
        let name = format!("restored-gone-{}", done.len());
        let (fake, pilot, claim) = flying(&name, &[]).await;
        pilot.reads(8).await;
        let backup = std::mem::take(&mut fake.script().hauls.hauls);
        fake.script().hauls.revision += 1;
        fake.tell();
        pilot.plans(json!([mission(&claim, done)])).await;
        let shown = pilot.reads(9).await;
        assert_eq!(shown["mine"], json!([]));
        // It is given up on.
        pilot.all_sent().await;
        fake.restore(backup);
        fake.hang_up();
        eventually("live", async || pilot.app.live().await["hauls"] == 1_009).await;
        // The page asks just once, and is the first to, as nothing is left to be
        // sent.
        pilot.hauls().await;
        if !done.is_empty() {
            fake.has_without_news(0, 0, [false, true, false, false])
                .await;
        }
        let shown = pilot.reads(1_009).await;
        assert_eq!(ids(&shown["mine"]), ["h1"]);
    }
}

#[tokio::test]
async fn the_page_gets_the_older_hauls_of_a_restored_server() {
    let mut old = haul("h1", &["p1"]);
    old["poster"] = json!({"id": "a1", "name": "Mira"});
    let mut new = old.clone();
    new["version"] = json!(9);
    new["title"] = json!("Changed later");
    let fake = Fake::hauls(vec![new]).await;
    let pilot = Pilot::new("restored-older", &fake).await;
    let shown = pilot.reads(7).await;
    assert_eq!(shown["mine"][0]["title"], "Changed later");
    fake.restore(vec![old]);
    fake.hang_up();
    let shown = pilot.reads(1_007).await;
    assert_eq!(shown["mine"][0]["title"], "Haul h1");
    assert_eq!(shown["open"][0]["title"], "Haul h1");
}

#[tokio::test]
async fn a_server_that_is_always_restored_does_not_keep_the_app_busy() {
    let fake = Fake::hauls(vec![haul("h1", &["p1", "p2"])]).await;
    let first = fake.give(0, 0, Some("a1"));
    let second = fake.give(0, 1, Some("a1"));
    fake.script().hauls.always_restored = true;
    let pilot = Pilot::new("restored-always", &fake).await;
    let missions = [("p1", first), ("p2", second)].map(|(part, claim)| {
        let claim = pilot.claim("h1", part, &claim);
        mission(&claim, &["everus"])
    });
    pilot.plans(json!(missions)).await;
    fake.has(0, 0, [false, true, false, false]).await;
    fake.has(0, 1, [false, true, false, false]).await;
    sleep(Duration::from_secs(2)).await;
    let asked = fake.seen("/v1/hauls/h1");
    assert!(asked < 80, "{asked}");
}

#[tokio::test]
async fn a_stop_undone_after_a_lost_answer_is_undone_on_the_server() {
    for restart in [false, true] {
        let name = format!("progress-unsure-{restart}");
        let (fake, pilot, claim) = flying(&name, &["everus"]).await;
        fake.has(0, 0, [false, true, false, false]).await;
        pilot.all_sent().await;
        fake.script().hauls.loses_answers = true;
        fake.script().hauls.settings = pilot.app.file.clone();
        let more = json!([mission(&claim, &["everus", "lorville"])]);
        pilot.plans(more).await;
        fake.has(0, 0, [false, true, true, false]).await;
        // The app could have been stopped at any time after that.
        let saved = fake.script().hauls.saved.clone();
        assert!(saved[0].sending.deliveries.contains("lorville"));
        let pilot = if restart {
            pilot.restart(|_| {}).await
        } else {
            pilot
        };
        pilot.plans(json!([mission(&claim, &["everus"])])).await;
        // Nobody knows what the server has.
        eventually("known", async || pilot.unsent().await == 1).await;
        fake.wrong(None);
        fake.has(0, 0, [false, true, false, false]).await;
        pilot.all_sent().await;
    }
}

#[tokio::test]
async fn a_request_that_was_too_slow_is_sent_again() {
    let slow = r#"{"error": "too_slow", "message": "No."}"#;
    for (number, fault) in [
        Fault::Status(408, slow),
        Fault::Status(408, "slow"),
        Fault::Status(503, r#"{"error": "bad_request", "message": "No."}"#),
    ]
    .into_iter()
    .enumerate()
    {
        let (fake, pilot, claim) = flying(&format!("progress-slow-{number}"), &[]).await;
        fake.wrong(Some((PROGRESS, fault)));
        pilot.plans(json!([mission(&claim, &["everus"])])).await;
        eventually("tried", async || fake.seen(PROGRESS) >= 2).await;
        fake.wrong(None);
        fake.has(0, 0, [false, true, false, false]).await;
    }
}

#[tokio::test]
async fn the_longest_list_a_server_can_have_is_read() {
    // Four bytes for each letter.
    let long = |count: usize| "\u{1f680}".repeat(count);
    let hauls = (0..250).map(|number| {
        let mut haul = haul(&format!("h{number}"), &["p1"]);
        haul["title"] = json!(long(100));
        haul["poster"]["name"] = json!(long(32));
        for key in STOPS {
            let stops = (0..6).map(|at| {
                let mut stop = stop(&format!("{key}-{at}"));
                stop["place"]["name"] = json!(long(80));
                stop
            });
            haul["parts"][0][key] = stops.collect();
        }
        if number >= 200 {
            haul["closed_at"] = json!(9_000);
            haul["outcome"] = json!("delivered");
        }
        haul
    });
    let hauls: Vec<_> = hauls.collect();
    let me = json!({"id": "a1"});
    let length: usize = hauls
        .iter()
        .map(|it| summary(it, &me).to_string().len())
        .sum();
    assert!(length as u64 > ANSWER_LIMIT);
    let fake = Fake::hauls(hauls).await;
    let pilot = Pilot::new("hauls-longest", &fake).await;
    let shown = pilot.reads(7).await;
    assert_eq!(shown["state"], "ready");
    assert_eq!(shown["open"].as_array().unwrap().len(), 200);
    assert_eq!(shown["closed"].as_array().unwrap().len(), 50);
}

#[tokio::test]
async fn a_server_cannot_fill_the_memory_with_hauls() {
    // Many of them, and large ones.
    for (name, count, parts) in [("many", 200, 1), ("large", 25, 150)] {
        let names: Vec<_> = (0..parts).map(|number| format!("p{number}")).collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let mut hauls: Vec<_> = (0..count)
            .map(|number| haul(&format!("h{number}"), &names))
            .collect();
        for haul in &mut hauls {
            for part in haul["parts"].as_array_mut().unwrap() {
                part["holder"] = json!({"id": "a1", "name": "Mira"});
                part["claim"] = json!("c1");
                if parts > 1 {
                    part["pickups"][0]["cargo"][0]["commodity"] = json!("c".repeat(80));
                    part["pickups"][0]["place"]["name"] = json!("n".repeat(80));
                }
            }
        }
        let size = hauls[0].to_string().len();
        let room = WHOLE_LIMIT.min(WHOLE_BYTES / size);
        assert!(count > room, "{size}");
        let fake = Fake::hauls(hauls).await;
        let pilot = Pilot::new(&format!("hauls-{name}"), &fake).await;
        // The one that is flown matters most, wherever it is in the list.
        let last = format!("h{}", count / 2);
        let claim = pilot.claim(&last, "p0", &json!("c1"));
        pilot.plans(json!([mission(&claim, &[])])).await;
        let shown = pilot.reads(7).await;
        assert_eq!(shown["state"], "ready");
        assert_eq!(shown["open"].as_array().unwrap().len(), count);
        let mine = ids(&shown["mine"]);
        assert!(mine.contains(&last.as_str()));
        assert!(mine.len() <= room, "{} of {room}", mine.len());
        assert!(mine.len() > room / 2, "{} of {room}", mine.len());
        assert!(shown["mine"].to_string().len() <= WHOLE_BYTES);
        // After each list, one of them can fail or turn out to be too much.
        assert!(fake.seen("/v1/hauls/h") <= room + fake.seen(LIST));
    }
}

#[tokio::test]
async fn hauls_there_is_no_room_for_are_not_asked_for_over_and_over() {
    let count = WHOLE_LIMIT + 10;
    let hauls = (0..count).map(|number| {
        let mut haul = haul(&format!("h{number}"), &["p1"]);
        haul["closed_at"] = json!(9_000);
        haul["outcome"] = json!("cancelled");
        haul
    });
    let fake = Fake::hauls(hauls.collect()).await;
    let pilot = Pilot::new("hauls-no-room", &fake).await;
    let flown = (0..count).map(|number| {
        let claim = pilot.claim(&format!("h{number}"), "p1", &json!("c1"));
        mission(&claim, &[])
    });
    pilot.plans(flown.collect()).await;
    let shown = pilot.reads(7).await;
    assert_eq!(shown["mine"].as_array().unwrap().len(), WHOLE_LIMIT);
    // A slow machine can lose the live connection, which is a reason to ask.
    eventually("rest", async || {
        let asked = fake.seen("/v1/hauls");
        let started = Instant::now();
        while started.elapsed() < NEWS_EVERY * 3 {
            pilot.hauls().await;
            sleep(Duration::from_millis(50)).await;
        }
        fake.seen("/v1/hauls") == asked
    })
    .await;
}

#[tokio::test]
async fn changes_by_others_are_fetched_at_a_pace() {
    let fake = Fake::hauls(vec![haul("h1", &["p1", "p2"])]).await;
    let pilot = Pilot::new("hauls-pace", &fake).await;
    pilot.reads(7).await;
    let started = Instant::now();
    let before = fake.seen(LIST);
    while started.elapsed() < NEWS_EVERY * 3 {
        fake.give(0, 0, Some("a2"));
        sleep(Duration::from_millis(30)).await;
    }
    let revision = fake.script().hauls.revision;
    pilot.reads(revision).await;
    let most = started.elapsed().as_millis() / NEWS_EVERY.as_millis() + 1;
    let asked = fake.seen(LIST) - before;
    assert!(asked as u128 <= most, "{asked} of {most}");
}

#[tokio::test]
async fn a_report_knows_whom_to_leave_out() {
    let app = App::new("hauls-private");
    let known = app.community.private_words();
    assert!(
        known.members.is_empty()
            && known.names.is_empty()
            && known.hosts.is_empty()
            && known.codes.is_empty()
    );

    let mut haul = haul("h1", &["p1"]);
    haul["title"] = json!("Jo's big one");
    haul["poster"]["name"] = json!("Poster Jo");
    let fake = Fake::hauls(vec![haul]).await;
    let state = json!({"type": "state", "online": ["a1"], "visible": true, "hauls": 7,
        "party": {"code": "K7M2QX", "leader": "a1", "members": [
            {"id": "a1", "name": "Mira", "online": true},
            {"id": "a4", "name": "Party Zoe", "online": true}]}});
    fake.greet(&format!("{state}\n"));
    let pilot = Pilot::new("private-words", &fake).await;
    let host = fake.address.strip_prefix("http://").unwrap();
    let all = async || {
        let known = pilot.app.community.private_words();
        let has = |list: &[String], name: &str| list.iter().any(|it| it == name);
        has(&known.names, "Test Org")
            && has(&known.hosts, host)
            && has(&known.codes, "K7M2QX")
            && ["Mira", "Party Zoe", "Poster Jo"]
                .iter()
                .all(|it| has(&known.members, it))
    };
    // The page reads the hauls once somebody looks at them.
    pilot.reads(7).await;
    eventually("known", all).await;
    let titled = async || {
        let known = pilot.app.community.private_words();
        known.titles == ["Jo's big one"]
    };
    eventually("titled", titled).await;
}

// What somebody has marked elsewhere.

/// How the page is told of it.
fn marked(claim: &Claim, pickups: Value, deliveries: Value) -> Value {
    json!([{"id": claim.id, "part": claim.part, "claim": claim.claim,
        "pickups": pickups, "deliveries": deliveries}])
}

#[tokio::test]
async fn a_stop_marked_in_a_browser_is_told_to_the_page_and_then_settled() {
    let (fake, pilot, claim) = flying("elsewhere-told", &[]).await;
    let shown = pilot.reads(8).await;
    assert_eq!(shown.get("elsewhere"), None);
    fake.mark("everus", true);
    fake.mark("baijini", true);
    let told = marked(&claim, json!({"everus": true}), json!({"baijini": true}));
    pilot.is_told(told.clone()).await;
    // For as long as the page hasn't written it, but never as unsent.
    let shown = pilot.hauls().await;
    assert_eq!((&shown["elsewhere"], &shown["unsent"]), (&told, &json!(0)));
    let asked = fake.seen("/v1/hauls/h1");
    pilot
        .plans(json!([mission(&claim, &["everus", "baijini"])]))
        .await;
    let shown = pilot.hauls().await;
    assert_eq!(shown.get("elsewhere"), None);
    assert_eq!(shown["unsent"], 0);
    pilot.has_settled(&claim, &["everus", "baijini"]).await;
    sleep(A_WHILE).await;
    assert_eq!(fake.seen("/v1/hauls/h1"), asked, "the server knows");
    // Taken back there, and then here.
    fake.mark("everus", false);
    pilot
        .is_told(marked(&claim, json!({"everus": false}), json!({})))
        .await;
    pilot.plans(json!([mission(&claim, &["baijini"])])).await;
    pilot.has_settled(&claim, &["baijini"]).await;
    assert_eq!(fake.progress().len(), 0);
    pilot.plans(json!([mission(&claim, &[])])).await;
    fake.has(0, 0, [false; 4]).await;
    pilot.all_sent().await;
    assert_eq!(pilot.hauls().await.get("elsewhere"), None);
}

#[tokio::test]
async fn a_stop_unticked_right_after_it_was_taken_over_is_the_players_doing() {
    let (fake, pilot, claim) = flying("elsewhere-at-once", &[]).await;
    pilot.reads(8).await;
    for removed in [false, true] {
        fake.mark("everus", true);
        pilot
            .is_told(marked(&claim, json!({"everus": true}), json!({})))
            .await;
        // Faster than anything here can look.
        pilot
            .plan
            .set(json!({"missions": [mission(&claim, &["everus"])]}));
        pilot.plan.set(json!({"missions": [mission(&claim, &[])]}));
        if removed {
            pilot.plan.set(json!({"missions": []}));
        }
        fake.has(0, 0, [false; 4]).await;
        pilot.all_sent().await;
        assert_eq!(pilot.hauls().await.get("elsewhere"), None);
    }
}

#[tokio::test]
async fn a_stop_ticked_while_it_was_marked_elsewhere_is_settled() {
    let (fake, pilot, claim) = flying("elsewhere-both", &[]).await;
    pilot.reads(8).await;
    fake.wrong(Some(("/v1/hauls/h1/", Fault::Status(503, "gone"))));
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    assert_eq!(pilot.unsent().await, 1);
    fake.wrong(None);
    fake.mark("everus", true);
    pilot.all_sent().await;
    pilot.has_settled(&claim, &["everus"]).await;
    pilot.plans(json!([mission(&claim, &[])])).await;
    fake.has(0, 0, [false; 4]).await;
}

#[tokio::test]
async fn what_was_marked_while_the_app_was_off_or_offline_is_told_later() {
    for restart in [false, true] {
        let name = format!("elsewhere-later-{restart}");
        let (fake, pilot, claim) = flying(&name, &["everus"]).await;
        fake.has(0, 0, [false, true, false, false]).await;
        pilot.has_settled(&claim, &["everus"]).await;
        let pilot = if restart {
            pilot.restart(|_| fake.mark("arc-l1", true)).await
        } else {
            fake.fault(Some(Fault::Status(502, "gone")));
            fake.hang_up();
            fake.mark("arc-l1", true);
            // Something else is ticked meanwhile.
            let more = json!([mission(&claim, &["everus", "lorville"])]);
            pilot.plans(more).await;
            pilot.becomes("unreachable").await;
            fake.fault(None);
            pilot
        };
        pilot
            .is_told(marked(&claim, json!({"arc-l1": true}), json!({})))
            .await;
        fake.has(0, 0, [true, true, !restart, false]).await;
        pilot.all_sent().await;
        let all: &[&str] = if restart {
            &["everus", "arc-l1"]
        } else {
            &["everus", "arc-l1", "lorville"]
        };
        pilot.plans(json!([mission(&claim, all)])).await;
        pilot.has_settled(&claim, all).await;
        assert_eq!(pilot.hauls().await.get("elsewhere"), None);
    }
}

#[tokio::test]
async fn a_mark_taken_back_before_the_page_has_written_it_is_not_sent() {
    let (fake, pilot, claim) = flying("elsewhere-back", &[]).await;
    pilot.reads(8).await;
    fake.mark("everus", true);
    pilot
        .is_told(marked(&claim, json!({"everus": true}), json!({})))
        .await;
    fake.mark("everus", false);
    // Known here, and to the page if it asks again.
    pilot.reads(10).await;
    assert_eq!(pilot.hauls().await.get("elsewhere"), None);
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    pilot
        .is_told(marked(&claim, json!({"everus": false}), json!({})))
        .await;
    assert_eq!(pilot.unsent().await, 0);
    pilot.plans(json!([mission(&claim, &[])])).await;
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), 0);
    assert_eq!(pilot.hauls().await.get("elsewhere"), None);
    // From now on it is the player's again.
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    fake.has(0, 0, [false, true, false, false]).await;
}

#[tokio::test]
async fn a_part_in_several_trips_is_marked_in_all_of_them() {
    let (fake, pilot, claim) = flying("elsewhere-trips", &[]).await;
    let trips =
        |first: &[&str], second: &[&str]| json!([mission(&claim, first), mission(&claim, second)]);
    pilot.plans(trips(&["everus"], &[])).await;
    fake.mark("everus", true);
    let told = marked(&claim, json!({"everus": true}), json!({}));
    pilot.is_told(told).await;
    pilot.plans(trips(&["everus"], &["everus"])).await;
    pilot.has_settled(&claim, &["everus"]).await;
    assert_eq!(pilot.hauls().await.get("elsewhere"), None);
    assert_eq!(fake.progress().len(), 0);
    // One of them is enough for the whole part not to be done.
    pilot.plans(trips(&["everus"], &[])).await;
    fake.has(0, 0, [false; 4]).await;
}

#[tokio::test]
async fn an_old_plan_learns_what_was_marked_and_undone_since() {
    let (fake, pilot, claim) = flying("elsewhere-old", &["lorville", "baijini"]).await;
    fake.has(0, 0, [false, false, true, true]).await;
    pilot.all_sent().await;
    let old = fs::read(&pilot.file).unwrap();
    fake.mark("everus", true);
    pilot
        .is_told(marked(&claim, json!({"everus": true}), json!({})))
        .await;
    pilot
        .plans(json!([mission(&claim, &["everus", "lorville", "baijini"])]))
        .await;
    // One is undone here, and one elsewhere.
    pilot
        .plans(json!([mission(&claim, &["everus", "baijini"])]))
        .await;
    fake.has(0, 0, [false, true, false, true]).await;
    pilot.all_sent().await;
    fake.mark("baijini", false);
    pilot
        .is_told(marked(&claim, json!({}), json!({"baijini": false})))
        .await;
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    pilot.has_settled(&claim, &["everus"]).await;
    let sent = fake.progress().len();
    // The file comes from a backup.
    let pilot = pilot.restart(|it| fs::write(&it.file, &old).unwrap()).await;
    let undone = json!({"lorville": false, "baijini": false});
    pilot
        .is_told(marked(&claim, json!({"everus": true}), undone))
        .await;
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    // An old copy that puts the mission back does the same.
    pilot.plans(json!([])).await;
    pilot.plans(json!([mission(&claim, &[])])).await;
    pilot
        .is_told(marked(&claim, json!({"everus": true}), json!({})))
        .await;
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), sent);
    assert_eq!(fake.done(0, 0), [false, true, false, false]);
}

#[tokio::test]
async fn marks_belong_to_one_claim_of_one_account() {
    let (fake, pilot, old) = flying("elsewhere-claims", &[]).await;
    let mut foreign = old.clone();
    foreign.server = "x".repeat(43);
    pilot
        .plans(json!([mission(&old, &[]), mission(&foreign, &[])]))
        .await;
    fake.mark("everus", true);
    pilot
        .is_told(marked(&old, json!({"everus": true}), json!({})))
        .await;
    // Freed, and claimed again by the same player.
    fake.give(0, 0, None);
    let new = pilot.claim("h1", "p1", &fake.give(0, 0, Some("a1")));
    fake.mark("arc-l1", true);
    let missions = json!([
        mission(&old, &[]),
        mission(&new, &[]),
        mission(&foreign, &[])
    ]);
    pilot.plans(missions).await;
    pilot
        .is_told(marked(&new, json!({"arc-l1": true}), json!({})))
        .await;
    // Not for a part that was given back here either.
    let path = format!("{HAULS}/h1/parts/p1/claim");
    let body = json!({"claim": new.claim});
    pilot.app.act("DELETE", &path, body).await;
    assert_eq!(pilot.hauls().await.get("elsewhere"), None);
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), 0);
}

#[tokio::test]
async fn the_last_stop_marked_elsewhere_is_told_although_that_closes_the_haul() {
    let fake = Fake::hauls(vec![haul("h1", &["p1"])]).await;
    let claim = fake.give(0, 0, Some("a1"));
    let pilot = Pilot::new("elsewhere-last", &fake).await;
    let claim = pilot.claim("h1", "p1", &claim);
    let most = ["everus", "arc-l1"];
    pilot.plans(json!([mission(&claim, &most)])).await;
    fake.has(0, 0, [true, true, false, false]).await;
    pilot.all_sent().await;
    // The player ticks one of the last two just as somebody marks both.
    fake.script().hauls.meddles = vec![(0, 0, "lorville", true)];
    fake.script().hauls.mark(0, 0, "baijini", true);
    let more = json!([mission(&claim, &["everus", "arc-l1", "lorville"])]);
    pilot.plans(more).await;
    fake.has(0, 0, [true; 4]).await;
    fake.tell();
    pilot
        .is_told(marked(&claim, json!({}), json!({"baijini": true})))
        .await;
    let all = ["everus", "arc-l1", "lorville", "baijini"];
    pilot.plans(json!([mission(&claim, &all)])).await;
    pilot.all_sent().await;
    assert_eq!(pilot.hauls().await.get("elsewhere"), None);
}

#[tokio::test]
async fn nothing_is_told_of_a_part_that_was_given_up() {
    let (fake, pilot, claim) = flying("elsewhere-over", &[]).await;
    fake.mark("everus", true);
    {
        let mut script = fake.script();
        script.hauls.hauls[0]["closed_at"] = json!(5);
        script.hauls.hauls[0]["outcome"] = json!("cancelled");
        script.hauls.raise(0);
    }
    fake.tell();
    pilot
        .is_told(marked(&claim, json!({"everus": true}), json!({})))
        .await;
    // Too late.
    pilot.plans(json!([mission(&claim, &["lorville"])])).await;
    pilot.all_sent().await;
    assert_eq!(pilot.hauls().await.get("elsewhere"), None);
}

#[tokio::test]
async fn a_restored_server_is_asked_before_the_page_is_told_anything() {
    let (fake, pilot, claim) = flying("elsewhere-restored", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    fake.mark("lorville", true);
    pilot
        .is_told(marked(&claim, json!({}), json!({"lorville": true})))
        .await;
    let backup = fake.script().hauls.hauls.clone();
    // Since then, one is undone here.
    pilot
        .plans(json!([mission(&claim, &["arc-l1", "lorville"])]))
        .await;
    fake.has(0, 0, [true, false, true, false]).await;
    pilot.has_settled(&claim, &["arc-l1", "lorville"]).await;
    // And one is marked elsewhere that the plan never had.
    let mut backup = backup;
    backup[0]["parts"][0]["deliveries"][1]["done"] = json!(true);
    fake.wrong(Some((PROGRESS, Fault::Status(503, "gone"))));
    fake.restore(backup);
    fake.hang_up();
    eventually("new epoch", async || {
        let saved = settings::haul_progress(&pilot.app.file);
        saved.iter().any(|it| it.epoch == "e1")
    })
    .await;
    let told = marked(&claim, json!({}), json!({"baijini": true}));
    pilot.is_told(told.clone()).await;
    assert_eq!(pilot.unsent().await, 1);
    fake.wrong(None);
    // What the player did is as it was, in both ways.
    fake.has(0, 0, [true, false, true, true]).await;
    pilot.all_sent().await;
    assert_eq!(pilot.hauls().await["elsewhere"], told);
}

#[tokio::test]
async fn an_untouched_part_is_settled_with_a_restored_server_too() {
    let (fake, pilot, claim) = flying("elsewhere-untouched", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.plans(json!([mission(&claim, &[])])).await;
    fake.has(0, 0, [false; 4]).await;
    pilot.all_sent().await;
    let mut backup = fake.script().hauls.hauls.clone();
    // From the time in between.
    backup[0]["parts"][0]["pickups"][1]["done"] = json!(true);
    fake.restore(backup);
    fake.hang_up();
    fake.has(0, 0, [false; 4]).await;
    pilot.all_sent().await;
    fake.mark("lorville", true);
    pilot
        .is_told(marked(&claim, json!({}), json!({"lorville": true})))
        .await;
}

#[tokio::test]
async fn what_is_being_sent_was_not_marked_elsewhere() {
    let (fake, pilot, claim) = flying("elsewhere-sending", &[]).await;
    pilot.reads(8).await;
    fake.script().hauls.loses_answers = true;
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    fake.has(0, 0, [false, true, false, false]).await;
    // Undone before the answer came, which never does. The live connection tells
    // of the haul, but the list can't be had.
    pilot.plans(json!([mission(&claim, &[])])).await;
    fake.wrong(Some((PROGRESS, Fault::Status(503, "gone"))));
    fake.tell();
    let shown = pilot.reads(9).await;
    assert_eq!(shown.get("elsewhere"), None);
    assert_eq!(shown["unsent"], 1);
    fake.wrong(None);
    fake.has(0, 0, [false; 4]).await;
}

#[tokio::test]
async fn progress_decided_by_an_older_version_is_decided_again() {
    let (fake, pilot, claim) = flying("changed-again", &[]).await;
    pilot.reads(8).await;
    fake.script().hauls.meddles = vec![(0, 0, "arc-l1", true), (0, 0, "baijini", true)];
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    // Without it, the first mark would have been undone.
    fake.has(0, 0, [true, true, false, true]).await;
    let sent = fake.progress();
    let versions: Vec<_> = sent.iter().map(|it| it["version"].as_u64()).collect();
    assert_eq!(versions, [Some(2), Some(3), Some(4)]);
    pilot.all_sent().await;
    let marked = marked(&claim, json!({"arc-l1": true}), json!({"baijini": true}));
    pilot.is_told(marked).await;
}

#[tokio::test]
async fn a_haul_that_changes_all_the_time_gets_the_usual_waits() {
    let (fake, pilot, claim) = flying("changed-always", &[]).await;
    pilot.reads(8).await;
    let changed = r#"{"error": "haul_changed", "message": "No."}"#;
    fake.wrong(Some((PROGRESS, Fault::Status(409, changed))));
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    // It waits after every three tries. One that was seen halfway doesn't count.
    let mut before = (0, 0);
    eventually("three tries", async || {
        let (failures, of_all) = pilot.app.community.failures();
        assert_eq!(of_all, 0, "other hauls have nothing to do with it");
        let now = (failures, fake.seen(PROGRESS));
        let is_next = now.0 == before.0 + 1;
        let tries = now.1 - before.1;
        if now.0 != before.0 {
            before = now;
        }
        is_next && now.0 > 1 && tries == 3
    })
    .await;
    assert_eq!(pilot.unsent().await, 1);
    fake.wrong(None);
    fake.has(0, 0, [false, true, false, false]).await;
}

#[tokio::test]
async fn an_older_server_takes_progress_with_a_version_as_well() {
    let (fake, pilot, claim) = flying("changed-older", &[]).await;
    fake.script().hauls.ignores_versions = true;
    fake.script().hauls.meddles = vec![(0, 1, "arc-l1", true)];
    pilot.plans(json!([mission(&claim, &["everus"])])).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.all_sent().await;
    assert_eq!(fake.progress().len(), 1);
}

#[tokio::test]
async fn what_0_12_has_settled_still_counts() {
    let (fake, pilot, claim) = flying("elsewhere-0-12", &["everus"]).await;
    fake.has(0, 0, [false, true, false, false]).await;
    pilot.has_settled(&claim, &["everus"]).await;
    let kept = settings::haul_progress(&pilot.app.file);
    let pilot = pilot
        .restart(|it| {
            // Just as 0.12.0 writes it.
            let text = fs::read_to_string(&it.app.file).unwrap();
            let mut settings: Value = serde_json::from_str(&text).unwrap();
            settings["haul_progress"] = json!([{"server": claim.server, "id": "h1", "part": "p1",
                "claim": claim.claim, "revision": kept[0].revision, "epoch": "e0",
                "pickups": ["everus"], "deliveries": [],
                "sending": {"pickups": [], "deliveries": []}}]);
            fs::write(&it.app.file, settings.to_string()).unwrap();
            // Marked while that couldn't tell the page.
            fake.mark("arc-l1", true);
            fake.mark("everus", false);
        })
        .await;
    let told = json!({"arc-l1": true, "everus": false});
    pilot.is_told(marked(&claim, told, json!({}))).await;
    assert_eq!(pilot.unsent().await, 0);
    assert_eq!(fake.progress().len(), 1);
}

// Crews.

/// Posted by `a2`, as a server that knows crews tells of it.
fn crewed_haul(id: &str, parts: &[&str]) -> Value {
    let mut haul = haul(id, parts);
    for part in haul["parts"].as_array_mut().unwrap() {
        part["seats"] = json!(0);
        part["crew"] = json!([]);
    }
    haul
}

/// A server on which `a1` holds the first part of `h1` with two open seats, and
/// so many of them as are named are taken.
async fn crew_server(crew: &[&str]) -> (Fake, Value) {
    let fake = Fake::hauls(vec![crewed_haul("h1", &["p1", "p2"])]).await;
    let claim = fake.give(0, 0, Some("a1"));
    {
        let mut script = fake.script();
        script.hauls.lists_free_parts = true;
        script.hauls.hauls[0]["parts"][0]["seats"] = json!(2);
        for id in crew {
            script.hauls.join(0, 0, id, "loading");
        }
    }
    fake.tell();
    (fake, claim)
}

/// Another member with a companion of their own.
async fn another(name: &str, fake: &Fake, id: &str) -> Pilot {
    fake.script().signs_in_as = Some(json!({"id": id, "name": "Kit", "role": "member"}));
    Pilot::new(name, fake).await
}

/// The holder `a1` and `a3` of their crew, both with the part in their plan.
struct Crew {
    fake: Fake,
    holder: Pilot,
    mate: Pilot,
    theirs: Claim,
    mine: Claim,
}

async fn a_crew(name: &str) -> Crew {
    let (fake, claim) = crew_server(&["a3"]).await;
    let holder = Pilot::new(&format!("{name}-holder"), &fake).await;
    let mate = another(&format!("{name}-mate"), &fake, "a3").await;
    let theirs = holder.claim("h1", "p1", &claim);
    let mine = mate.claim("h1", "p1", &claim);
    assert_ne!(theirs.server, mine.server);
    holder.plans(json!([mission(&theirs, &[])])).await;
    mate.plans(json!([mission(&mine, &[])])).await;
    holder.reads(9).await;
    mate.reads(9).await;
    Crew {
        fake,
        holder,
        mate,
        theirs,
        mine,
    }
}

#[tokio::test]
async fn crews_reach_the_page_and_so_does_the_claim_of_ones_crew() {
    let (fake, claim) = crew_server(&["a3", "a4"]).await;
    {
        let mut script = fake.script();
        script.hauls.hauls[0]["parts"][0]["crew"][1]["role"] = json!("Captain!");
    }
    let mate = another("crew-shown", &fake, "a3").await;
    let shown = mate.reads(9).await;
    assert_eq!(shown["crews"], true);
    assert_eq!(ids(&shown["mine"]), ["h1"]);
    let listed = &shown["open"][0];
    let numbers = (&listed["mine"], &listed["crewed"], &listed["seats"]);
    assert_eq!(numbers, (&json!(0), &json!(1), &json!(0)));
    let parts = &shown["mine"][0]["parts"];
    assert_eq!(parts[0]["claim"], claim);
    assert_eq!(parts[0]["seats"], 2);
    assert_eq!(
        parts[0]["crew"],
        json!([{"id": "a3", "name": "Name a3", "role": "loading"},
            {"id": "a4", "name": "Name a4", "role": "crew"}])
    );
    assert_eq!(parts[1]["claim"], Value::Null);
    // Nobody else is told the claim.
    let other = another("crew-other", &fake, "a5").await;
    let path = format!("{HAULS}/h1");
    let haul = other.app.act("GET", &path, Value::Null).await;
    assert_eq!(haul["parts"][0]["claim"], Value::Null);
    let shown = other.hauls().await;
    assert_eq!(shown["mine"], json!([]));
    // Even a server that tells too much.
    let mut loud = crewed_haul("h1", &["p1"]);
    loud["parts"][0]["holder"] = json!({"id": "a1", "name": "Mira"});
    loud["parts"][0]["claim"] = json!("c9");
    fake.script().hauls.says = Some(loud);
    let haul = other.app.act("GET", &path, Value::Null).await;
    assert_eq!(haul["parts"][0]["claim"], Value::Null);
    fake.script().hauls.says = None;
    // What is said of a problem may not name anybody in a crew.
    let mut known = crate::feedback::words::Community::default();
    let key = mate.app.community.current_key().unwrap();
    mate.app.community.add_words_of_hauls(&key, &mut known);
    assert!(
        known.members.contains(&"Name a4".to_owned()),
        "{:?}",
        known.members
    );
    // Open seats are counted as long as the part is held and not delivered.
    fake.script().hauls.leave(0, 0, "a4");
    fake.tell();
    eventually("a seat", async || {
        mate.hauls().await["open"][0]["seats"] == 1
    })
    .await;
    // Something the player does shows at once, counted the same way.
    let body = json!({"role": "escort", "holder": "a1"});
    let crew = format!("{HAULS}/h1/parts/p1/crew");
    mate.app.act("PUT", &crew, body).await;
    let shown = mate.hauls().await;
    assert_eq!(shown["open"][0]["crewed"], 1);
    assert_eq!(shown["open"][0]["seats"], 1);
}

#[tokio::test]
async fn nonsense_about_crews_never_reaches_the_page() {
    let (fake, _) = crew_server(&[]).await;
    let pilot = Pilot::new("crew-wrong", &fake).await;
    pilot.reads(8).await;
    let mate = |id: &str| json!({"id": id, "name": "x", "role": "loading"});
    let wrong = |key: &str, value: Value| {
        let mut wrong = crewed_haul("h1", &["p1"]);
        wrong["parts"][0]["holder"] = json!({"id": "a1", "name": "Mira"});
        wrong["parts"][0][key] = value;
        wrong
    };
    let many: Vec<_> = (0..8).map(|at| mate(&format!("m{at}"))).collect();
    for wrong in [
        wrong("seats", json!(8)),
        wrong("seats", json!(-1)),
        wrong("seats", json!("all")),
        wrong("crew", json!(many)),
        wrong("crew", json!([mate("a b")])),
        wrong("crew", json!([mate("a3"), mate("a3")])),
        wrong("crew", json!([mate("a1")])),
        wrong("crew", json!([{"id": "a3", "name": "x"}])),
    ] {
        fake.script().hauls.says = Some(wrong);
        let path = format!("{HAULS}/h1");
        let code = pilot.refused("GET", &path, Value::Null).await;
        assert_eq!(code, "unreachable");
    }
}

#[tokio::test]
async fn seats_and_crews_are_passed_on() {
    let (fake, claim) = crew_server(&[]).await;
    let holder = Pilot::new("crew-passes", &fake).await;
    let mate = another("crew-passes-mate", &fake, "a3").await;
    holder.reads(8).await;
    mate.reads(8).await;
    let sent = || {
        let script = fake.script();
        let mut changes = script.sent.iter().rev();
        let last = changes.find(|(it, _)| !it.starts_with("GET")).unwrap();
        last.clone()
    };
    let part = format!("{HAULS}/h1/parts/p1");
    let (seats, crew) = (format!("{part}/seats"), format!("{part}/crew"));
    let body = json!({"claim": claim, "seats": 1, "reward": 5});
    let haul = holder.app.act("PUT", &seats, body).await;
    assert_eq!(haul["parts"][0]["seats"], 1);
    let only = json!({"claim": claim, "seats": 1});
    assert_eq!(sent(), ("PUT /v1/hauls/h1/parts/p1/seats".into(), only));
    let own = json!({"role": "flying", "holder": "a1"});
    assert_eq!(holder.refused("PUT", &crew, own.clone()).await, "own_part");
    let joins = json!({"role": "loading", "holder": "a1"});
    let mut given = joins.clone();
    given["ship"] = json!("Secret");
    let haul = mate.app.act("PUT", &crew, given).await;
    assert_eq!(haul["parts"][0]["crew"][0]["role"], "loading");
    assert_eq!(sent(), ("PUT /v1/hauls/h1/parts/p1/crew".into(), joins));
    let shown = mate.hauls().await;
    assert_eq!(ids(&shown["mine"]), ["h1"]);
    assert_eq!(shown["open"][0]["crewed"], 1);
    let none = json!({"claim": claim, "seats": 0});
    assert_eq!(holder.refused("PUT", &seats, none).await, "seats_taken");
    let stale = json!({"role": "escort", "holder": "a9"});
    assert_eq!(mate.refused("PUT", &crew, stale).await, "part_taken");
    // Leaving is one's own, and so is coming back.
    let seat = format!("{crew}/a3");
    let haul = mate.app.act("DELETE", &seat, Value::Null).await;
    assert_eq!(haul["parts"][0]["crew"], json!([]));
    let path = "DELETE /v1/hauls/h1/parts/p1/crew/a3";
    assert_eq!(sent(), (path.into(), Value::Null));
    assert_eq!(mate.hauls().await["mine"], json!([]));
    let joins = json!({"role": "escort", "holder": "a1"});
    mate.app.act("PUT", &crew, joins.clone()).await;
    // Whom the holder removes can't.
    let body = json!({"claim": claim});
    holder.app.act("DELETE", &seat, body.clone()).await;
    assert_eq!(sent(), (path.into(), body));
    assert_eq!(mate.refused("PUT", &crew, joins).await, "not_allowed");
    // Nothing that could lead elsewhere goes into a path or to the server.
    let before = fake.seen("/v1/hauls/h1/parts");
    for wrong in ["..%2Fme", "a%3Fb"] {
        let path = format!("{crew}/{wrong}");
        assert_eq!(
            mate.refused("DELETE", &path, Value::Null).await,
            "not_found"
        );
    }
    let wrong = json!({"role": "x", "holder": "../me"});
    assert_eq!(mate.refused("PUT", &crew, wrong).await, "not_found");
    let wrong = json!({"claim": "a b"});
    assert_eq!(holder.refused("DELETE", &seat, wrong).await, "not_found");
    assert_eq!(fake.seen("/v1/hauls/h1/parts"), before);
}

#[tokio::test]
async fn the_free_parts_are_listed_for_the_page() {
    let mut second = crewed_haul("h2", &["p3", "p4"]);
    second["title"] = json!(" Big\u{202e} haul ");
    let fake = Fake::hauls(vec![crewed_haul("h1", &["p1", "p2"]), second]).await;
    fake.give(0, 0, Some("a2"));
    let app = App::new("free-parts");
    app.community.start();
    let pilot = Pilot::with(app);
    let path = format!("{HAULS}/free-parts");
    let free = async || pilot.app.act("GET", &path, Value::Null).await;
    let nothing = |state: &str| json!({"state": state, "revision": null, "parts": []});
    assert_eq!(free().await, nothing("signed_out"));
    pilot.app.sign_in(&fake).await;
    // A server from before crews.
    assert_eq!(free().await, nothing("unsupported"));
    fake.script().hauls.lists_free_parts = true;
    let shown = free().await;
    assert_eq!(shown["state"], "ready");
    assert_eq!(shown["revision"], 8);
    let parts = shown["parts"].as_array().unwrap();
    let listed: Vec<_> = parts
        .iter()
        .map(|it| json!([it["haul"], it["part"]["id"], it["number"], it["of"]]))
        .collect();
    assert_eq!(
        json!(listed),
        json!([["h2", "p3", 1, 2], ["h2", "p4", 2, 2], ["h1", "p2", 2, 2]])
    );
    assert_eq!(parts[0]["title"], "Big haul");
    assert_eq!(parts[0]["poster"]["name"], "Bo");
    assert_eq!(parts[0]["part"]["pickups"][0]["place"]["id"], "arc-l1");
    // Nothing of the player's went along.
    {
        let script = fake.script();
        let asked = script
            .sent
            .iter()
            .filter(|(it, _)| it.contains("free-parts"));
        assert!(asked.clone().all(|(_, body)| body.is_null()));
        assert_eq!(asked.count(), 2);
    }
    let good = json!({"haul": "h1", "title": "x", "poster": null, "number": 1, "of": 1,
        "part": part("p1")});
    let list = |parts: Value| json!({"epoch": "e0", "revision": 9, "parts": parts});
    let with = |key: &str, value: Value| {
        let mut wrong = good.clone();
        wrong[key] = value;
        list(json!([wrong]))
    };
    let mut held = part("p1");
    held["holder"] = json!({"id": "a2", "name": "Bo"});
    for wrong in [
        json!([]),
        list(json!([good, good])),
        list(json!(vec![good.clone(); FREE_LIMIT + 1])),
        with("haul", json!("../me")),
        with("number", json!(0)),
        with("number", json!(2)),
        with("of", json!(PART_LIMIT + 1)),
        with("poster", json!({"id": "a b", "name": "x"})),
        with("part", held),
    ] {
        fake.script().hauls.says = Some(wrong.clone());
        assert_eq!(free().await, nothing("unreachable"), "{wrong}");
    }
    fake.script().hauls.says = Some(list(json!([good])));
    assert_eq!(free().await["state"], "ready");
    fake.script().hauls.says = None;
    fake.fault(Some(Fault::Status(502, "gone")));
    assert_eq!(free().await, nothing("unreachable"));
}

#[tokio::test]
async fn two_of_a_crew_who_tick_at_the_same_moment_both_count() {
    let crew = a_crew("crew-race").await;
    let (fake, claim) = (&crew.fake, &crew.theirs.claim);
    fake.script().hauls.races = Some((Arc::new(Barrier::new(2)), 2));
    let first = json!([mission(&crew.theirs, &["everus"])]);
    let second = json!([mission(&crew.mine, &["arc-l1"])]);
    tokio::join!(crew.holder.plans(first), crew.mate.plans(second));
    fake.has(0, 0, [true, true, false, false]).await;
    crew.holder.all_sent().await;
    crew.mate.all_sent().await;
    // Both went by the same version, so one of them had to decide again.
    let sent = fake.progress();
    assert!(sent.len() >= 3, "{sent:?}");
    assert_eq!(sent[0]["version"], sent[1]["version"]);
    assert!(sent.iter().all(|it| it["claim"] == *claim));
    // Each is told what the other has done, and writes it down.
    fake.tell();
    crew.holder
        .is_told(marked(&crew.theirs, json!({"arc-l1": true}), json!({})))
        .await;
    crew.mate
        .is_told(marked(&crew.mine, json!({"everus": true}), json!({})))
        .await;
    let both = ["everus", "arc-l1"];
    crew.holder
        .plans(json!([mission(&crew.theirs, &both)]))
        .await;
    crew.mate.plans(json!([mission(&crew.mine, &both)])).await;
    let count = sent.len();
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), count);
    assert_eq!(fake.done(0, 0), [true, true, false, false]);
}

#[tokio::test]
async fn what_one_of_a_crew_unticks_of_anothers_stays_unticked() {
    let crew = a_crew("crew-untick").await;
    let fake = &crew.fake;
    crew.holder
        .plans(json!([mission(&crew.theirs, &["everus"])]))
        .await;
    fake.has(0, 0, [false, true, false, false]).await;
    fake.tell();
    crew.mate
        .is_told(marked(&crew.mine, json!({"everus": true}), json!({})))
        .await;
    crew.mate
        .plans(json!([mission(&crew.mine, &["everus"])]))
        .await;
    crew.mate.has_settled(&crew.mine, &["everus"]).await;
    crew.mate.plans(json!([mission(&crew.mine, &[])])).await;
    fake.has(0, 0, [false; 4]).await;
    // The holder hasn't written that yet, and does something else meanwhile.
    fake.tell();
    crew.holder
        .is_told(marked(&crew.theirs, json!({"everus": false}), json!({})))
        .await;
    crew.holder
        .plans(json!([mission(&crew.theirs, &["everus", "lorville"])]))
        .await;
    fake.has(0, 0, [false, false, true, false]).await;
    crew.holder
        .plans(json!([mission(&crew.theirs, &["lorville"])]))
        .await;
    crew.holder.all_sent().await;
    sleep(A_WHILE).await;
    assert_eq!(fake.done(0, 0), [false, false, true, false]);
}

#[tokio::test]
async fn nothing_more_is_sent_for_who_is_removed_while_a_tick_is_on_its_way() {
    let crew = a_crew("crew-removed").await;
    let fake = &crew.fake;
    fake.script().hauls.ousts = Some((0, 0, "a3"));
    crew.mate
        .plans(json!([mission(&crew.mine, &["everus"])]))
        .await;
    eventually("sent", async || fake.seen(PROGRESS) == 1).await;
    crew.mate.all_sent().await;
    fake.tell();
    eventually("out", async || crew.mate.hauls().await["mine"] == json!([])).await;
    crew.mate
        .plans(json!([mission(&crew.mine, &["everus", "arc-l1"])]))
        .await;
    sleep(A_WHILE).await;
    assert_eq!(fake.seen(PROGRESS), 1);
    assert_eq!(fake.done(0, 0), [false; 4]);
    assert_eq!(crew.mate.unsent().await, 0);
    assert_eq!(crew.mate.hauls().await.get("elsewhere"), None);
    // The holder goes on as before.
    crew.holder
        .plans(json!([mission(&crew.theirs, &["baijini"])]))
        .await;
    fake.has(0, 0, [false, false, false, true]).await;
}

#[tokio::test]
async fn a_part_given_back_ends_it_for_the_crew() {
    let crew = a_crew("crew-given-back").await;
    let fake = &crew.fake;
    fake.fault(Some(Fault::Status(502, "gone")));
    fake.hang_up();
    crew.mate
        .plans(json!([mission(&crew.mine, &["everus"])]))
        .await;
    assert_eq!(crew.mate.unsent().await, 1);
    fake.script().hauls.claim(0, 0, None);
    fake.script().hauls.claim(0, 0, Some("a2"));
    fake.tell();
    fake.fault(None);
    crew.mate.all_sent().await;
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), 0);
    assert_eq!(fake.done(0, 0), [false; 4]);
}

#[tokio::test]
async fn a_haul_closed_with_somebody_elses_tick_is_told_to_the_others() {
    let (fake, claim) = crew_server(&["a3"]).await;
    // Only the one part, so that its last stop closes the haul.
    fake.script().hauls.hauls[0]["parts"]
        .as_array_mut()
        .unwrap()
        .pop();
    let holder = Pilot::new("crew-closed-holder", &fake).await;
    let mate = another("crew-closed-mate", &fake, "a3").await;
    let theirs = holder.claim("h1", "p1", &claim);
    let mine = mate.claim("h1", "p1", &claim);
    let most = ["everus", "arc-l1", "lorville"];
    holder.plans(json!([mission(&theirs, &most)])).await;
    mate.plans(json!([mission(&mine, &[])])).await;
    fake.has(0, 0, [true, true, true, false]).await;
    // The crew member ticks the last two, one of which the holder has done,
    // and the other is the last of all.
    let last = ["lorville", "baijini"];
    mate.plans(json!([mission(&mine, &last)])).await;
    fake.has(0, 0, [true; 4]).await;
    mate.all_sent().await;
    fake.tell();
    holder
        .is_told(marked(&theirs, json!({}), json!({"baijini": true})))
        .await;
    let all = ["everus", "arc-l1", "lorville", "baijini"];
    holder.plans(json!([mission(&theirs, &all)])).await;
    holder.all_sent().await;
    // The crew member learns the rest, although the haul is closed.
    mate.is_told(marked(
        &mine,
        json!({"arc-l1": true, "everus": true}),
        json!({}),
    ))
    .await;
    let sent = fake.progress().len();
    mate.plans(json!([mission(&mine, &all)])).await;
    sleep(A_WHILE).await;
    assert_eq!(fake.progress().len(), sent);
    assert_eq!(mate.unsent().await, 0);
}

#[tokio::test]
async fn what_one_of_a_crew_ticks_offline_joins_what_the_others_did() {
    let crew = a_crew("crew-offline").await;
    let fake = &crew.fake;
    // Only the crew member is away.
    crew.mate.app.community.state().session = None;
    crew.mate.app.community.wake();
    crew.mate
        .plans(json!([mission(&crew.mine, &["everus"])]))
        .await;
    let mate = crew.mate.restart(|_| {}).await;
    crew.holder
        .plans(json!([mission(&crew.theirs, &["lorville"])]))
        .await;
    fake.has(0, 0, [false, true, true, false]).await;
    mate.all_sent().await;
    fake.tell();
    mate.is_told(marked(&crew.mine, json!({}), json!({"lorville": true})))
        .await;
}

#[tokio::test]
async fn whoever_comes_back_to_a_crew_undoes_nothing_with_an_old_plan() {
    for elsewhere in [false, true] {
        let crew = a_crew(&format!("crew-back-{elsewhere}")).await;
        let fake = &crew.fake;
        crew.mate
            .plans(json!([mission(&crew.mine, &["everus"])]))
            .await;
        fake.has(0, 0, [false, true, false, false]).await;
        crew.mate.has_settled(&crew.mine, &["everus"]).await;
        let path = format!("{HAULS}/h1/parts/p1/crew");
        if elsewhere {
            // On another device.
            fake.script().hauls.leave(0, 0, "a3");
            fake.tell();
            eventually("out", async || crew.mate.hauls().await["mine"] == json!([])).await;
        } else {
            let seat = format!("{path}/a3");
            crew.mate.app.act("DELETE", &seat, Value::Null).await;
        }
        // The holder unticks it, while the other still has it ticked.
        fake.mark("everus", false);
        crew.mate
            .plans(json!([mission(&crew.mine, &["everus"])]))
            .await;
        sleep(A_WHILE).await;
        assert_eq!(fake.progress().len(), 1, "nothing while out");
        if elsewhere {
            fake.script().hauls.join(0, 0, "a3", "loading");
            fake.tell();
        } else {
            let body = json!({"role": "loading", "holder": "a1"});
            crew.mate.app.act("PUT", &path, body).await;
        }
        crew.mate
            .is_told(marked(&crew.mine, json!({"everus": false}), json!({})))
            .await;
        sleep(A_WHILE).await;
        assert_eq!(fake.done(0, 0), [false; 4]);
        // And what they do from now on counts again.
        crew.mate
            .plans(json!([mission(&crew.mine, &["lorville"])]))
            .await;
        fake.has(0, 0, [false, false, true, false]).await;
    }
}
