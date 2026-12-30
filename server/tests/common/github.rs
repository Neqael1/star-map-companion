//! A stand-in for GitHub with one repository. It is as strict as GitHub about
//! what it is asked, and can be told to fail in many ways.
#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use base64ct::{Base64, Encoding};
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use serde_json::{Value, json};
use tokio::time::sleep;

use super::fake_discord::listen;

pub const REPOSITORY: &str = "octocat/feedback";
pub const TOKEN: &str = "github_pat_the-feedback-token";

/// What a request is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Look,
    List,
    Read,
    Write,
    Delete,
    ListIssues,
    OpenIssue,
}

/// What goes wrong with it.
#[derive(Clone, Copy)]
pub enum Fail {
    Status(u16),
    /// Like a missing permission, except for what it says.
    Busy,
    Hang,
    /// It is done, but the answer gets lost.
    Lose,
    /// It is done, but there is no answer for a long time.
    DoAndHang,
}

#[derive(Clone, Debug)]
pub struct Issue {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
}

#[derive(Default)]
struct Memory {
    look: Value,
    files: BTreeMap<String, Vec<u8>>,
    issues: Vec<Issue>,
    /// How often each act still works before it fails, and how often it does.
    fails: Vec<(Act, Fail, usize, usize)>,
    acts: Vec<Act>,
    /// Becomes public after so many more changes.
    public_after: Option<usize>,
    changing: Arc<AtomicBool>,
    /// The text of issues that are refused for what is in them.
    refused: Option<String>,
}

/// A change being made, also if whoever asked for it is gone before it ends.
struct Changing(Arc<AtomicBool>);

impl Drop for Changing {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

type Shared = Arc<Mutex<Memory>>;

#[derive(Clone)]
pub struct FakeGitHub {
    pub url: String,
    memory: Shared,
}

type Answer = Result<Response, Response>;

fn refusal(status: u16, message: &str) -> Response {
    let status = StatusCode::from_u16(status).unwrap();
    // GitHub never sends the token back, but nothing should rely on that.
    let message = format!("{message} {TOKEN}");
    (status, Json(json!({ "message": message }))).into_response()
}

fn sha(bytes: &[u8]) -> String {
    let blob = [format!("blob {}\0", bytes.len()).as_bytes(), bytes].concat();
    let hash = digest(&SHA1_FOR_LEGACY_USE_ONLY, &blob);
    hash.as_ref().iter().map(|it| format!("{it:02x}")).collect()
}

impl FakeGitHub {
    pub async fn start() -> Self {
        let listener = listen().await;
        let url = format!("http://{}", listener.local_addr().unwrap());
        let memory = Shared::default();
        let app = Router::new()
            .route("/repos/octocat/feedback", get(look))
            .route(
                "/repos/octocat/feedback/contents/{*path}",
                get(read).put(write).delete(delete),
            )
            .route(
                "/repos/octocat/feedback/issues",
                get(list_issues).post(open_issue),
            )
            .layer(DefaultBodyLimit::max(8 * 1024 * 1024))
            .with_state(memory.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let github = Self { url, memory };
        github.start_over();
        github
    }

    /// Be a private repository with nothing in it, where all works.
    pub fn start_over(&self) {
        let look = json!({
            "name": "feedback", "private": true, "visibility": "private", "archived": false,
            "disabled": false, "has_issues": true, "has_pages": false,
            "default_branch": "main",
        });
        *self.memory.lock().unwrap() = Memory {
            look,
            ..Memory::default()
        };
    }

    /// Let the next requests of this kind fail.
    pub fn fail(&self, act: Act, how: Fail, times: usize) {
        self.memory.lock().unwrap().fails.push((act, how, 0, times));
    }

    /// Let one of them fail, after so many that work.
    pub fn fail_after(&self, act: Act, how: Fail, after: usize) {
        self.memory.lock().unwrap().fails.push((act, how, after, 1));
    }

    pub fn recover(&self) {
        self.memory.lock().unwrap().fails.clear();
    }

    /// Refuse all issues with this in their text.
    pub fn refuse_issues(&self, with: &str) {
        self.memory.lock().unwrap().refused = Some(with.into());
    }

    /// Change something about the repository.
    pub fn set(&self, name: &str, value: Value) {
        self.memory.lock().unwrap().look[name] = value;
    }

    pub fn become_public(&self, after: usize) {
        self.memory.lock().unwrap().public_after = Some(after);
    }

    pub fn files(&self) -> BTreeMap<String, Vec<u8>> {
        self.memory.lock().unwrap().files.clone()
    }

    pub fn put(&self, path: &str, bytes: &[u8]) {
        let mut memory = self.memory.lock().unwrap();
        memory.files.insert(path.into(), bytes.into());
    }

    pub fn issues(&self) -> Vec<Issue> {
        self.memory.lock().unwrap().issues.clone()
    }

    pub fn add_issue(&self, body: &str) {
        self.memory.lock().unwrap().issues.push(Issue {
            title: "Another".into(),
            body: body.into(),
            labels: Vec::new(),
        });
    }

    /// What it was asked since the last time.
    pub fn take_acts(&self) -> Vec<Act> {
        std::mem::take(&mut self.memory.lock().unwrap().acts)
    }

    pub fn has_seen(&self, act: Act) -> bool {
        self.memory.lock().unwrap().acts.contains(&act)
    }
}

/// Do what a request asks for, unless it is to fail.
async fn answer(
    memory: &Shared,
    headers: &HeaderMap,
    act: Act,
    work: impl FnOnce(&mut Memory) -> Answer,
) -> Response {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let is_change = matches!(act, Act::Write | Act::Delete | Act::OpenIssue);
    let (fail, changing) = {
        let mut memory = memory.lock().unwrap();
        memory.acts.push(act);
        assert!(
            header("user-agent")
                .unwrap()
                .starts_with("star-map-server/")
        );
        assert_eq!(header("x-github-api-version"), Some("2026-03-10"));
        let accept = header("accept").unwrap();
        assert!(accept.starts_with("application/vnd.github"), "{accept}");
        if header("authorization") != Some(&format!("Bearer {TOKEN}")) {
            return refusal(401, "Bad credentials");
        }
        let changing = is_change.then(|| {
            // Never while others could read it, nor two at a time.
            assert_eq!(memory.look["visibility"], "private");
            let was_changing = memory.changing.swap(true, Ordering::SeqCst);
            assert!(!was_changing, "two changes at once");
            Changing(memory.changing.clone())
        });
        let found = memory
            .fails
            .iter_mut()
            .find(|(failing, _, _, times)| *failing == act && *times > 0);
        let fail = found.and_then(|(_, how, before, times)| {
            if *before > 0 {
                *before -= 1;
                return None;
            }
            *times -= 1;
            Some(*how)
        });
        (fail, changing)
    };
    // Long enough for a second change to meet this one.
    if is_change {
        sleep(Duration::from_millis(10)).await;
    }
    let mut work = Some(work);
    let mut done = || {
        let mut memory = memory.lock().unwrap();
        let work = work.take().unwrap();
        let answer = work(&mut memory).unwrap_or_else(|refused| refused);
        if is_change && let Some(left) = memory.public_after {
            memory.public_after = left.checked_sub(1);
            if left == 1 {
                memory.look["visibility"] = json!("public");
                memory.look["private"] = json!(false);
            }
        }
        answer
    };
    match fail {
        None => done(),
        Some(Fail::Lose) => {
            done();
            refusal(502, "Server Error")
        }
        Some(Fail::DoAndHang) => {
            done();
            drop(changing);
            sleep(Duration::from_secs(3600)).await;
            refusal(502, "Server Error")
        }
        Some(Fail::Hang) => {
            drop(changing);
            sleep(Duration::from_secs(3600)).await;
            refusal(502, "Server Error")
        }
        Some(Fail::Busy) => refusal(403, "You have exceeded a secondary rate limit."),
        Some(Fail::Status(status)) => refusal(status, "Failed"),
    }
}

async fn look(State(memory): State<Shared>, headers: HeaderMap) -> Response {
    answer(&memory, &headers, Act::Look, |memory| {
        Ok(Json(memory.look.clone()).into_response())
    })
    .await
}

async fn read(
    State(memory): State<Shared>,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Response {
    let raw = headers["accept"] == "application/vnd.github.raw+json";
    let act = if raw { Act::Read } else { Act::List };
    answer(&memory, &headers, act, |memory| {
        if raw {
            let file = memory.files.get(&path);
            let file = file.ok_or_else(|| refusal(404, "Not Found"))?;
            return Ok(file.clone().into_response());
        }
        let below = format!("{path}/");
        let files = memory.files.iter().filter_map(|(path, bytes)| {
            let name = path.strip_prefix(&below)?;
            Some(json!({ "type": "file", "name": name, "path": path, "sha": sha(bytes) }))
        });
        let files: Vec<Value> = files.collect();
        if files.is_empty() {
            return Err(refusal(404, "Not Found"));
        }
        Ok(Json(files).into_response())
    })
    .await
}

fn body(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

/// Whether the change may be made to what is there now.
fn fits(memory: &Memory, path: &str, change: &Value) -> Result<(), Response> {
    let there = memory.files.get(path).map(|bytes| sha(bytes));
    match (there, change["sha"].as_str()) {
        (Some(_), None) => Err(refusal(422, "\"sha\" wasn't supplied.")),
        (there, given) if there.as_deref() != given => Err(refusal(409, "does not match")),
        _ => Ok(()),
    }
}

async fn write(
    State(memory): State<Shared>,
    Path(path): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let change = body(&bytes);
    answer(&memory, &headers, Act::Write, |memory| {
        fits(memory, &path, &change)?;
        assert_eq!(change["message"], "Add a feedback report");
        let content = Base64::decode_vec(change["content"].as_str().unwrap()).unwrap();
        memory.files.insert(path, content);
        Ok((StatusCode::CREATED, Json(json!({ "content": {} }))).into_response())
    })
    .await
}

async fn delete(
    State(memory): State<Shared>,
    Path(path): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let change = body(&bytes);
    answer(&memory, &headers, Act::Delete, |memory| {
        if !memory.files.contains_key(&path) {
            return Err(refusal(404, "Not Found"));
        }
        fits(memory, &path, &change)?;
        memory.files.remove(&path);
        Ok(Json(json!({ "content": null })).into_response())
    })
    .await
}

/// Newest first, in pages.
async fn list_issues(
    State(memory): State<Shared>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    answer(&memory, &headers, Act::ListIssues, |memory| {
        assert_eq!(query["state"], "all");
        assert_eq!((&*query["sort"], &*query["direction"]), ("created", "desc"));
        assert_eq!(query["since"].len(), "2026-12-30T00:00:00Z".len());
        let number = |name: &str| query[name].parse::<usize>().unwrap();
        let (size, page) = (number("per_page"), number("page"));
        let issues = memory.issues.iter().rev();
        let issues = issues.skip(size * (page - 1)).take(size);
        let issues = issues.map(|issue| json!({ "title": issue.title, "body": issue.body }));
        Ok(Json(issues.collect::<Vec<_>>()).into_response())
    })
    .await
}

async fn open_issue(State(memory): State<Shared>, headers: HeaderMap, bytes: Bytes) -> Response {
    let issue = body(&bytes);
    answer(&memory, &headers, Act::OpenIssue, |memory| {
        let labels = issue["labels"].as_array().unwrap();
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let refused = memory.refused.as_ref();
        if refused.is_some_and(|it| text(&issue["body"]).contains(it)) {
            return Err(refusal(422, "Validation Failed"));
        }
        memory.issues.push(Issue {
            title: text(&issue["title"]),
            body: text(&issue["body"]),
            labels: labels.iter().map(text).collect(),
        });
        Ok((
            StatusCode::CREATED,
            Json(json!({ "number": memory.issues.len() })),
        )
            .into_response())
    })
    .await
}
