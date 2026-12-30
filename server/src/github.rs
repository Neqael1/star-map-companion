//! The private repository at GitHub that feedback reports go to. Nothing is
//! written there without asking first, each time, whether it is still private.
//!
//! No sentence made here has anything from GitHub's answers in it, or from what
//! was sent, because these sentences end up in the log.

use std::time::Duration;

use base64ct::{Base64, Encoding};
use hyper::{
    Method, Request, StatusCode,
    body::Bytes,
    header::{self, HeaderValue},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};

use crate::https::{self, Answer};

const API: &str = "https://api.github.com";
/// GitHub keeps each version for at least two years after the next one.
const API_VERSION: &str = "2026-03-10";
const USER_AGENT: &str = concat!("star-map-server/", env!("CARGO_PKG_VERSION"));
const JSON: &str = "application/vnd.github+json";
const RAW: &str = "application/vnd.github.raw+json";

/// GitHub itself gives up after ten seconds.
const REQUEST_TIME: Duration = Duration::from_secs(10);
const ANSWER_LIMIT: usize = 256 * 1024;
/// For a page of issues, whose texts come along, and for a report.
const LARGE_ANSWER_LIMIT: usize = 4 * 1024 * 1024;
const ISSUES_PAGE: usize = 30;

/// GitHub refuses a file while it is still busy with the one before.
const CONFLICT_TRIES: u32 = 3;
const CONFLICT_PAUSE: Duration = Duration::from_millis(500);

/// To be waited, in seconds, if GitHub doesn't say how long.
const BUSY: u64 = 60;
const BUSY_MOST: u64 = 2 * 60 * 60;

const UNREACHABLE: &str = "GitHub could not be reached, so feedback reports have to wait. If this \
     stays, check that this server can use the internet and look up names.";

/// Why something didn't work, each with a sentence for whoever runs the server.
#[derive(Debug, PartialEq)]
pub enum Trouble {
    /// The repository can't be used until somebody has changed something.
    Unusable(String),
    /// The same, although the repository itself looks fine.
    Forbidden(String),
    /// GitHub wants to be left alone for so many seconds.
    Busy(u64),
    /// It may well work the next time.
    Passing(String),
}

/// What the token needs for a request, as GitHub names it.
#[derive(Clone, Copy)]
enum Needs {
    /// Every token has this one for the repositories it is for.
    Nothing,
    Contents,
    Issues,
}

/// Has no way to be printed, so that the token can't end up in a log.
pub struct Repository {
    api: String,
    name: String,
    /// The header, marked so that nothing shows it.
    token: HeaderValue,
}

/// A file as it goes into the repository.
pub struct Content {
    base64: String,
    /// What git calls it by.
    sha: String,
}

impl Content {
    pub fn new(bytes: &[u8]) -> Self {
        Self::encoded(bytes, Base64::encode_string(bytes))
    }

    /// `base64` is what `bytes` look like in it.
    pub fn encoded(bytes: &[u8], base64: String) -> Self {
        let mut hash = ring::digest::Context::new(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY);
        hash.update(format!("blob {}\0", bytes.len()).as_bytes());
        hash.update(bytes);
        let sha = hash.finish();
        let sha = sha.as_ref().iter().map(|byte| format!("{byte:02x}"));
        Self {
            base64,
            sha: sha.collect(),
        }
    }

    pub fn is(&self, file: &File) -> bool {
        self.sha == file.sha
    }
}

/// A file that is in the repository.
#[derive(Clone, Deserialize)]
pub struct File {
    pub name: String,
    sha: String,
}

#[derive(Deserialize)]
struct Found {
    private: bool,
    visibility: Option<String>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    disabled: bool,
    has_issues: Option<bool>,
    #[serde(default)]
    has_pages: bool,
}

#[derive(Deserialize)]
struct Issue {
    body: Option<String>,
}

#[derive(Serialize)]
struct Change<'a> {
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha: Option<&'a str>,
}

/// `owner/name` as GitHub allows it, which also needs no escaping in an address.
fn is_name(name: &str) -> bool {
    let is_plain = |text: &str, more: &[u8]| {
        text.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || more.contains(&byte))
    };
    name.split_once('/').is_some_and(|(owner, name)| {
        (1..=39).contains(&owner.len())
            && is_plain(owner, b"-_")
            && (1..=100).contains(&name.len())
            && is_plain(name, b"-_.")
            && !matches!(name, "." | "..")
    })
}

impl Repository {
    /// An error says what to change, without the token.
    pub fn new(name: String, token: &str) -> Result<Self, String> {
        if !is_name(&name) {
            return Err(
                "FEEDBACK_REPOSITORY must be the owner and the name of a repository at GitHub, \
                 such as octocat/feedback, and not its whole address."
                    .into(),
            );
        }
        let is_token = !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic());
        let header = HeaderValue::try_from(format!("Bearer {token}")).ok();
        let mut token = header.filter(|_| is_token).ok_or(
            "FEEDBACK_TOKEN must be one line, copied from GitHub when you made the token.",
        )?;
        token.set_sensitive(true);
        Ok(Self {
            api: API.into(),
            name,
            token,
        })
    }

    /// Use a stand-in on this computer.
    #[cfg(any(test, feature = "test-discord"))]
    #[cfg_attr(not(feature = "test-discord"), allow(dead_code))]
    pub fn replaced_by(self, url: &str) -> Result<Self, String> {
        if !https::is_stand_in(url) {
            return Err("TEST_GITHUB_URL must look like http://127.0.0.1:5100.".into());
        }
        let api = url.into();
        Ok(Self { api, ..self })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Where somebody finds a file or a folder of it in a browser.
    pub fn page(&self, path: &str) -> String {
        format!("https://github.com/{}/tree/HEAD/{path}", self.name)
    }

    /// Whether reports may go there: only as long as nobody else can read them.
    pub async fn confirm(&self) -> Result<(), Trouble> {
        let answer = self
            .ask(Method::GET, "", JSON, None, Needs::Nothing, ANSWER_LIMIT)
            .await?;
        let found: Found = read(&answer)?;
        let name = &self.name;
        let is_private = found.private && found.visibility.is_none_or(|it| it == "private");
        let problem = if !is_private {
            format!(
                "Others can read the repository {name}, so no feedback reports are sent there. \
                 Make it private, or make another one that is."
            )
        } else if found.has_pages {
            format!(
                "The repository {name} has a website (GitHub Pages) that others could read \
                 feedback reports on, so none are sent there. Turn it off."
            )
        } else if found.archived || found.disabled {
            format!("The repository {name} is archived or locked, so it takes no feedback reports.")
        } else if found.has_issues == Some(false) {
            format!(
                "Issues are turned off in the repository {name}, so it takes no feedback reports. \
                 Turn them on in its settings."
            )
        } else {
            return Ok(());
        };
        Err(Trouble::Unusable(problem))
    }

    /// The files in a folder: none if there is no such folder.
    pub async fn files(&self, folder: &str) -> Result<Vec<File>, Trouble> {
        let path = format!("/contents/{folder}");
        let sent = self.send(Method::GET, &path, JSON, None, ANSWER_LIMIT);
        let answer = sent.await?;
        if answer.status == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        read(&self.accept(answer, Needs::Contents)?)
    }

    /// What is in a file.
    pub async fn read(&self, path: &str) -> Result<Bytes, Trouble> {
        let path = format!("/contents/{path}");
        let limit = LARGE_ANSWER_LIMIT;
        self.ask(Method::GET, &path, RAW, None, Needs::Contents, limit)
            .await
    }

    /// Put a file there, in the place of `old` if that is given.
    pub async fn write(
        &self,
        path: &str,
        content: &Content,
        old: Option<&File>,
    ) -> Result<(), Trouble> {
        let change = Change {
            message: "Add a feedback report",
            content: Some(&content.base64),
            sha: old.map(|file| &*file.sha),
        };
        self.change_file(Method::PUT, path, &change).await
    }

    /// Take a file away, unless it is already gone.
    pub async fn delete(&self, path: &str, file: &File) -> Result<(), Trouble> {
        let change = Change {
            message: "Remove a file that a feedback report no longer has",
            content: None,
            sha: Some(&file.sha),
        };
        self.change_file(Method::DELETE, path, &change).await
    }

    async fn change_file(
        &self,
        method: Method,
        path: &str,
        change: &Change<'_>,
    ) -> Result<(), Trouble> {
        let path = format!("/contents/{path}");
        // Copies share their bytes.
        let body = Bytes::from(serde_json::to_vec(change).expect("a change is always JSON"));
        let mut tries = 1;
        loop {
            self.confirm().await?;
            let body = Some(body.clone());
            let sent = self.send(method.clone(), &path, JSON, body, ANSWER_LIMIT);
            let answer = sent.await?;
            if answer.status == StatusCode::CONFLICT && tries < CONFLICT_TRIES {
                tries += 1;
                sleep(CONFLICT_PAUSE).await;
                continue;
            }
            if method == Method::DELETE && answer.status == StatusCode::NOT_FOUND {
                return Ok(());
            }
            return self.accept(answer, Needs::Contents).map(drop);
        }
    }

    /// Whether there is an issue with this line, open or closed, among those that
    /// something happened to after `since`.
    pub async fn has_issue(&self, line: &str, since: &str) -> Result<bool, Trouble> {
        for page in 1.. {
            let path = format!(
                "/issues?state=all&sort=created&direction=desc&since={since}\
                 &per_page={ISSUES_PAGE}&page={page}"
            );
            let limit = LARGE_ANSWER_LIMIT;
            let answer = self
                .ask(Method::GET, &path, JSON, None, Needs::Issues, limit)
                .await?;
            let issues: Vec<Issue> = read(&answer)?;
            let has_line = |issue: &Issue| {
                let mut lines = issue.body.iter().flat_map(|body| body.lines());
                lines.any(|it| it == line)
            };
            if issues.iter().any(has_line) {
                return Ok(true);
            }
            if issues.len() < ISSUES_PAGE {
                break;
            }
        }
        Ok(false)
    }

    /// GitHub makes the label if there is none like it.
    pub async fn open_issue(&self, title: &str, body: &str, label: &str) -> Result<(), Trouble> {
        self.confirm().await?;
        let issue = json!({ "title": title, "body": body, "labels": [label] });
        let issue = Some(issue.to_string().into());
        let (needs, limit) = (Needs::Issues, ANSWER_LIMIT);
        self.ask(Method::POST, "/issues", JSON, issue, needs, limit)
            .await?;
        Ok(())
    }

    async fn ask(
        &self,
        method: Method,
        path: &str,
        accept: &'static str,
        body: Option<Bytes>,
        needs: Needs,
        limit: usize,
    ) -> Result<Bytes, Trouble> {
        let answer = self.send(method, path, accept, body, limit).await?;
        self.accept(answer, needs)
    }

    /// Send a request about this repository.
    async fn send(
        &self,
        method: Method,
        path: &str,
        accept: &'static str,
        body: Option<Bytes>,
        limit: usize,
    ) -> Result<Answer, Trouble> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}/repos/{}{path}", self.api, self.name))
            .header(header::USER_AGENT, USER_AGENT)
            .header(header::ACCEPT, accept)
            .header("x-github-api-version", API_VERSION)
            .header(header::AUTHORIZATION, &self.token);
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let unreachable = || Trouble::Passing(UNREACHABLE.into());
        let request = request.body(body.unwrap_or_default().into());
        let request = request.map_err(|_| unreachable())?;
        match timeout(REQUEST_TIME, https::send(request, limit)).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(_)) => Err(unreachable()),
            Err(_) => Err(Trouble::Passing(
                "GitHub took too long to answer, so feedback reports have to wait.".into(),
            )),
        }
    }

    /// The body of an answer, if it says that all went well.
    fn accept(&self, answer: Answer, needs: Needs) -> Result<Bytes, Trouble> {
        if answer.status.is_success() {
            return Ok(answer.body);
        }
        if let Some(seconds) = busy(&answer) {
            return Err(Trouble::Busy(seconds));
        }
        let name = &self.name;
        Err(match (answer.status, needs) {
            (StatusCode::UNAUTHORIZED, _) => Trouble::Unusable(
                "GitHub refused the token for feedback reports (401). It has expired or was \
                 deleted, or part of it is missing. Make a new one."
                    .into(),
            ),
            (status, _) if status.is_redirection() => Trouble::Unusable(format!(
                "The repository {name} has another name or owner by now. Change \
                 FEEDBACK_REPOSITORY."
            )),
            (StatusCode::FORBIDDEN | StatusCode::NOT_FOUND, Needs::Nothing) => {
                Trouble::Unusable(format!(
                    "GitHub shows no repository {name} to the token for feedback reports. Check \
                     FEEDBACK_REPOSITORY, and that the token is for this repository."
                ))
            }
            (StatusCode::FORBIDDEN | StatusCode::NOT_FOUND, needs) => {
                let missing = match needs {
                    Needs::Issues => "Issues",
                    _ => "Contents",
                };
                Trouble::Forbidden(format!(
                    "The token for feedback reports lacks a permission for the repository {name}. \
                     Give it \"{missing}: Read and write\" at GitHub, and start this server again."
                ))
            }
            (StatusCode::GONE, _) => Trouble::Forbidden(format!(
                "The repository {name} takes no issues, or this server is too old for GitHub. \
                 Turn on Issues in its settings, and update this server."
            )),
            (status, _) => Trouble::Passing(format!(
                "GitHub refused a request ({}), so feedback reports have to wait.",
                status.as_u16()
            )),
        })
    }
}

fn read<T: DeserializeOwned>(answer: &[u8]) -> Result<T, Trouble> {
    // The parser's own message could quote the answer, so it isn't used.
    serde_json::from_slice(answer)
        .map_err(|_| Trouble::Passing("GitHub's answer made no sense.".into()))
}

/// For how many seconds to ask nothing more, if that is what GitHub says. It has
/// no status of its own for this, but uses the one for missing permissions too.
fn busy(answer: &Answer) -> Option<u64> {
    let number = |name: &str| -> Option<u64> {
        let value = answer.headers.get(name)?;
        value.to_str().ok()?.trim().parse().ok()
    };
    if !matches!(
        answer.status,
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    ) {
        return None;
    }
    let after = number("retry-after").or_else(|| {
        let is_used_up = number("x-ratelimit-remaining") == Some(0);
        let reset = number("x-ratelimit-reset").filter(|_| is_used_up)?;
        Some(reset.saturating_sub(crate::web::unix_time() / 1000))
    });
    let is_told = || {
        let answer: Option<Value> = serde_json::from_slice(&answer.body).ok();
        let message = answer.as_ref().and_then(|it| it["message"].as_str());
        message.is_some_and(|it| it.to_lowercase().contains("rate limit"))
    };
    let is_busy = after.is_some() || answer.status == StatusCode::TOO_MANY_REQUESTS || is_told();
    is_busy.then(|| after.unwrap_or(BUSY).clamp(BUSY, BUSY_MOST))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, headers: &[(&'static str, &str)], body: &str) -> Answer {
        let headers = headers
            .iter()
            .map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap()));
        Answer {
            status: StatusCode::from_u16(status).unwrap(),
            headers: headers.collect(),
            body: body.to_owned().into(),
        }
    }

    #[test]
    fn a_repository_is_an_owner_and_a_name() {
        for right in ["octocat/feedback", "a-1/My_reports.2", "a/.github"] {
            assert!(is_name(right), "{right}");
        }
        for wrong in [
            "",
            "feedback",
            "/feedback",
            "octocat/",
            "octocat/..",
            "octocat/a/b",
            "octocat/a b",
            "octocat/a?b",
            "octocat/a%2e",
            "https://github.com/octocat/feedback",
            "octocat/é",
        ] {
            assert!(!is_name(wrong), "{wrong}");
        }
    }

    #[test]
    fn a_token_is_never_shown() {
        for wrong in ["", "two words", "two\nlines", "tökén"] {
            let refused = Repository::new("a/b".into(), wrong).err().unwrap();
            assert!(refused.starts_with("FEEDBACK_TOKEN "), "{refused}");
            assert!(wrong.is_empty() || !refused.contains(wrong));
        }
        let repository = Repository::new("a/b".into(), "github_pat_secret")
            .ok()
            .unwrap();
        assert_eq!(repository.api, "https://api.github.com");
        assert!(!format!("{:?}", repository.token).contains("secret"));
    }

    #[test]
    fn a_shipped_build_knows_no_other_address() {
        let repository = || Repository::new("a/b".into(), "token").ok().unwrap();
        for wrong in [
            "https://127.0.0.1:5100",
            "http://127.0.0.1:5100/",
            "http://example.org",
            "http://127.0.0.1.example.org",
        ] {
            assert!(repository().replaced_by(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn files_are_known_by_what_git_calls_them() {
        // From `git hash-object`.
        let content = Content::new(b"hello\n");
        assert_eq!(content.sha, "ce013625030ba8dba906f756967f9e9ca394464a");
        assert_eq!(content.base64, "aGVsbG8K");
    }

    #[test]
    fn being_too_busy_is_told_from_missing_permissions() {
        let secondary = r#"{"message":"You have exceeded a secondary rate limit."}"#;
        let forbidden = r#"{"message":"Resource not accessible by personal access token"}"#;
        let reset = (crate::web::unix_time() / 1000 + 600).to_string();
        let used_up = [
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", &*reset),
        ];
        assert_eq!(busy(&answer(403, &[], forbidden)), None);
        assert_eq!(busy(&answer(500, &[("retry-after", "90")], "")), None);
        assert_eq!(busy(&answer(403, &[], secondary)), Some(BUSY));
        assert_eq!(busy(&answer(429, &[], "")), Some(BUSY));
        assert_eq!(busy(&answer(403, &[("retry-after", "90")], "")), Some(90));
        assert_eq!(busy(&answer(429, &[("retry-after", "0")], "")), Some(BUSY));
        let long = [("retry-after", "99999999")];
        assert_eq!(busy(&answer(429, &long, "")), Some(BUSY_MOST));
        let seconds = busy(&answer(403, &used_up, forbidden)).unwrap();
        assert!((BUSY..=600).contains(&seconds), "{seconds}");
        let left = [("x-ratelimit-remaining", "12"), ("x-ratelimit-reset", "1")];
        assert_eq!(busy(&answer(403, &left, forbidden)), None);
    }

    #[test]
    fn what_github_says_is_never_quoted() {
        let repository = Repository::new("a/b".into(), "github_pat_secret")
            .ok()
            .unwrap();
        for status in [301, 400, 401, 403, 404, 409, 410, 422, 500, 503] {
            for needs in [Needs::Nothing, Needs::Contents, Needs::Issues] {
                let answer = answer(status, &[], r#"{"message":"github_pat_secret"}"#);
                let sentence = match repository.accept(answer, needs).unwrap_err() {
                    Trouble::Unusable(told) | Trouble::Forbidden(told) | Trouble::Passing(told) => {
                        told
                    }
                    Trouble::Busy(_) => panic!("{status}"),
                };
                assert!(sentence.ends_with('.') && !sentence.contains("secret"));
            }
        }
    }
}
