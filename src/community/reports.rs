//! Passing a report about the companion on to the people who look after it, for
//! communities whose owner has set that up. What is in a report is decided in
//! `feedback`; from here it goes to the server of the community as it is.
use std::time::Duration;

use axum::http::Method;
use serde::Deserialize;
use serde_json::Value;
use tokio::{
    sync::Mutex as AsyncMutex,
    time::{Instant, timeout},
};

use super::{ANSWER_LIMIT, Address, Community, Trouble, request, share::fingerprint, unexpected};
use crate::feedback::words;

/// An answer to whether the server takes reports is good for so long.
const KNOWN: Duration = Duration::from_secs(60);
/// Without any answer it is asked again sooner. Reports are made while the
/// player types, so not each time.
const UNKNOWN: Duration = Duration::from_secs(10);
/// Should the server not answer, what it said before counts for so long.
const REMEMBERED: Duration = Duration::from_secs(10 * 60);
/// The player is waiting for the report to be shown.
const MOMENT: Duration = Duration::from_secs(3);
/// A picture can take long to send, and then the server passes the report on,
/// which takes it up to 25 seconds. This is so many times the usual patience.
const PATIENCE: u32 = 6;

#[derive(Default)]
pub struct Reports(pub(super) AsyncMutex<Option<Asked>>);

pub(super) struct Asked {
    address: Address,
    /// Until when there is no need to ask again.
    pub(super) fresh: Instant,
    /// Until when its last yes counts, if there was one.
    pub(super) yes: Option<Instant>,
}

/// The community that takes reports, and as whom the player would send one.
#[derive(Clone)]
pub struct Taker {
    pub name: String,
    /// The player's name there.
    pub player: String,
    /// See `Community::account`.
    pub account: String,
}

#[derive(Deserialize)]
struct Abilities {
    #[serde(default)]
    feedback: bool,
}

/// Why a report wasn't passed on.
pub struct Refusal {
    pub code: String,
    pub message: String,
}

impl Refusal {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

const UNREACHABLE: &str = "Could not reach your community's server. Your report is still here: try again in a moment, or save it as a file.";
const UNAVAILABLE: &str = "Your community's server can't pass on reports right now. Your report is still here: try again later, or save it as a file.";
const SIGNED_OUT: &str =
    "Sign in to your community again to send this report, or save it as a file.";
const OTHER: &str = "You're signed in to another community or as somebody else by now. Look at the report again before you send it.";

/// In words that fit a report. They are shown on a paired phone too, so none of
/// them tells where the community is.
fn refusal(trouble: Trouble) -> Refusal {
    let Trouble::Refused {
        code,
        message,
        wait,
    } = trouble
    else {
        return Refusal::new("unreachable", UNREACHABLE);
    };
    let is_short = wait.is_some_and(|wait| wait <= Duration::from_secs(60));
    let message = match &*code {
        "feedback_unavailable" => UNAVAILABLE,
        "signed_out" => SIGNED_OUT,
        "too_slow" => {
            "The report took too long to reach your community's server. Try again, or send it without the picture."
        }
        "rate_limited" if is_short => {
            "Your community's server is still busy with another report. Try again in a moment."
        }
        "rate_limited" => {
            "Your community's server takes no more reports for now. Try again tomorrow, or save this one as a file."
        }
        "not_found" => {
            "Your community's server doesn't take reports any more. Save this one as a file instead."
        }
        "update_required" | "server_outdated" => &message,
        _ => "Your community's server didn't accept this report. Save it as a file instead.",
    };
    Refusal {
        message: message.into(),
        code,
    }
}

impl Community {
    /// The community to offer for a report, if its server takes them. Asks the
    /// server at most now and then, and doesn't wait long for it.
    pub async fn takes_reports(&self) -> Option<Taker> {
        let (address, taker, quiet) = {
            let state = self.state();
            let session = state.session.as_ref().filter(|_| state.attempt.is_none())?;
            let address = session.key.as_ref()?.address.clone();
            let taker = Taker {
                name: state.server.as_ref()?.name.clone(),
                player: session.account.name.clone(),
                account: fingerprint(&address, &session.account.id),
            };
            let quiet = session.quiet_until.is_some_and(|it| it > Instant::now());
            (address, taker, quiet)
        };
        let mut asked = self.0.reports.0.lock().await;
        if asked.as_ref().is_some_and(|it| it.address != address) {
            *asked = None;
        }
        let is_known = asked.as_ref().is_some_and(|it| Instant::now() < it.fresh);
        if !is_known && !quiet {
            let asking = self.read::<Abilities>(&address, Method::GET, "/v1/status", None, None);
            let answer = timeout(MOMENT, asking).await;
            let now = Instant::now();
            let before = asked.as_ref().and_then(|it| it.yes);
            let (yes, fresh) = match answer {
                Ok(Ok(can)) => (can.feedback.then_some(now + REMEMBERED), KNOWN),
                _ => (before.filter(|yes| now < *yes), UNKNOWN),
            };
            *asked = Some(Asked {
                address,
                fresh: now + fresh,
                yes,
            });
        }
        let takes = asked.as_ref().is_some_and(|it| it.yes.is_some());
        takes.then_some(taker)
    }

    /// Send a report as whoever it was made for, and to nobody else.
    pub async fn send_report(&self, account: &str, body: &Value) -> Result<(), Refusal> {
        let key = self.key().await.map_err(|message| {
            if self.state().session.is_none() {
                Refusal::new("signed_out", SIGNED_OUT)
            } else {
                Refusal::new("unreachable", &message)
            }
        })?;
        let is_same = self.signed_in_as().is_some_and(|(current, me)| {
            current == key && fingerprint(&key.address, &me) == account
        });
        if !is_same {
            return Err(Refusal::new("other_community", OTHER));
        }
        let path = "/v1/feedback";
        let request = request(&key.address, Method::POST, path, Some(&key), Some(body));
        let patience = self.0.patience * PATIENCE;
        let sending = self.send_within(&key.address, Some(&key), request, ANSWER_LIMIT, patience);
        let answer = sending.await.and_then(|answer| {
            let is_ours = answer["id"] == body["report"]["id"];
            is_ours
                .then_some(())
                .ok_or_else(|| unexpected(&key.address))
        });
        // A server that is slow with this can still be there for the rest.
        if let Err(trouble @ Trouble::Refused { code, .. }) = &answer {
            self.note(&key, Some(trouble)).await;
            if code == "not_found" {
                *self.0.reports.0.lock().await = Some(Asked {
                    address: key.address.clone(),
                    fresh: Instant::now() + KNOWN,
                    yes: None,
                });
            }
        }
        answer.map_err(refusal)
    }

    /// What no report may say about the community.
    pub fn private_words(&self) -> words::Community {
        let mut known = words::Community::default();
        {
            let state = self.state();
            let attempt = state.attempt.as_ref().map(|attempt| &attempt.server);
            for server in state.server.iter().chain(attempt) {
                known.names.push(server.name.clone());
                known.secrets.push(server.address.host().to_owned());
            }
            if let Some(session) = &state.session {
                known.members.push(session.account.name.clone());
                known.members.push(session.account.id.clone());
            }
        }
        if let Some(key) = self.current_key() {
            self.0.live.add_people(&key, &mut known);
            self.add_words_of_hauls(&key, &mut known);
        }
        known
    }
}
