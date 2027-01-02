//! Passing a report about the companion on to the people who look after it, for
//! communities whose owner has set that up. What is in a report is decided in
//! `feedback`; from here it goes to the server of the community as it is.
use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use axum::http::Method;
use serde_json::Value;
use tokio::time::{Instant, timeout};

use super::{
    ANSWER_LIMIT, Address, Community, How, Trouble, request, share::fingerprint, unexpected,
};
use crate::feedback::words;

/// An answer to whether the server takes reports is good for so long.
const KNOWN: Duration = Duration::from_secs(60);
/// A server that has gone quiet but took reports before is asked again after this.
const QUIET: Duration = Duration::from_secs(10);
/// Should the server not answer, what it said before counts for so long.
const REMEMBERED: Duration = Duration::from_secs(10 * 60);
/// The player is waiting for the report to be shown.
const MOMENT: Duration = Duration::from_secs(3);
/// Reports are made while the player types. Once a server has let one of them
/// wait in vain, the next ones only wait as long as one that is there needs.
const BRIEF: Duration = Duration::from_millis(500);
/// A picture can take long to send, and then the server passes the report on,
/// which takes it up to 25 seconds. This is so many times the usual patience.
const PATIENCE: u32 = 6;

/// What is known of whether a server takes reports.
#[derive(Default)]
pub struct Reports(Mutex<Asked>);

#[derive(Default)]
pub(super) struct Asked {
    /// Whom the rest is about.
    address: Option<Address>,
    /// What it said last, unless that is too long ago.
    pub(super) takes: Option<bool>,
    /// Until when there is no need to ask again.
    pub(super) fresh: Option<Instant>,
    /// Until when a yes counts if there is no answer any more.
    pub(super) lasts: Option<Instant>,
    /// A question is under way.
    pub(super) is_asking: bool,
    /// The last question had no answer.
    is_silent: bool,
}

impl Asked {
    fn is_about(&self, address: &Address) -> bool {
        self.address.as_ref() == Some(address)
    }

    /// Note an answer, or that there was none.
    pub(super) fn learn(&mut self, takes: Option<bool>) {
        let now = Instant::now();
        self.is_silent = takes.is_none();
        if takes.is_some() {
            self.takes = takes;
            self.fresh = Some(now + KNOWN);
            self.lasts = Some(now + REMEMBERED);
        } else if self.takes == Some(true) && self.lasts.is_some_and(|it| now < it) {
            self.fresh = Some(now + QUIET);
        } else {
            self.takes = None;
            self.fresh = None;
        }
    }
}

impl Reports {
    pub(super) fn asked(&self) -> MutexGuard<'_, Asked> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn learn(&self, address: &Address, takes: Option<bool>) {
        let mut asked = self.asked();
        if asked.is_about(address) {
            asked.learn(takes);
        }
    }
}

/// Whether the player can send a report to a community.
pub enum Offer {
    /// There is none, or its server takes no reports.
    None,
    /// Its server couldn't be asked.
    Unknown(Taker),
    Takes(Taker),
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

/// Whether the server takes reports, if this is what a server says of itself.
/// Those from before there were reports say nothing about them.
fn takes(status: &Value) -> Option<bool> {
    status["api"].is_object().then_some(())?;
    status.get("feedback").map_or(Some(false), Value::as_bool)
}

/// Why a report wasn't passed on.
pub struct Refusal {
    pub code: String,
    pub message: String,
}

impl Refusal {
    pub fn not_offered() -> Self {
        Self::new("not_offered", NOT_OFFERED)
    }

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

const NOT_OFFERED: &str =
    "Your community doesn't take reports. Save this one as a file, or report it in public.";

/// In words that fit a report. They are shown on a paired phone too, so none of
/// them tells where the community is.
fn refusal(trouble: Trouble, has_picture: bool) -> Refusal {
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
        "too_large" if has_picture => {
            "The picture is too big for the way to your community's server. Send the report without the picture."
        }
        "too_large" => {
            "This report is too big for the way to your community's server. Leave out the plan or the game's log, or save it as a file."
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
    /// The community to offer for a report. Asks its server at most now and then,
    /// and doesn't wait long for it.
    pub async fn takes_reports(&self) -> Offer {
        let (address, taker, is_quiet) = {
            let state = self.state();
            // Also before the keyring has handed over the key, which isn't needed
            // to ask this.
            let (Some(session), Some(server)) = (&state.session, &state.server) else {
                return Offer::None;
            };
            let key = session.key.as_ref();
            let address = key.map_or(&server.address, |key| &key.address).clone();
            let taker = Taker {
                name: server.name.clone(),
                player: session.account.name.clone(),
                account: fingerprint(&address, &session.account.id),
            };
            let is_quiet = session.quiet_until.is_some_and(|it| it > Instant::now());
            (address, taker, is_quiet)
        };
        if let Some(wait) = self.may_ask(&address, is_quiet) {
            // It goes on when this has waited long enough, for the next report.
            let community = self.clone();
            let asked = address.clone();
            let asking = tokio::spawn(async move {
                let takes = community.ask_whether_it_takes(&asked).await;
                let mut state = community.0.reports.asked();
                if state.is_about(&asked) {
                    state.is_asking = false;
                    state.learn(takes);
                }
            });
            let _ = timeout(wait, asking).await;
        }
        let asked = self.0.reports.asked();
        let is_fresh = asked.fresh.is_some_and(|it| Instant::now() < it);
        let lasts = asked.lasts.is_some_and(|it| Instant::now() < it);
        match asked.takes.filter(|_| asked.is_about(&address)) {
            Some(true) if lasts => Offer::Takes(taker),
            Some(false) if is_fresh => Offer::None,
            _ => Offer::Unknown(taker),
        }
    }

    /// Whether to ask a server now, and how long to wait for the answer. If so,
    /// it counts as being asked from here on.
    pub(super) fn may_ask(&self, address: &Address, is_quiet: bool) -> Option<Duration> {
        let mut asked = self.0.reports.asked();
        if !asked.is_about(address) {
            *asked = Asked {
                address: Some(address.clone()),
                ..Asked::default()
            };
        }
        let is_fresh = asked.fresh.is_some_and(|it| Instant::now() < it);
        if is_fresh || is_quiet || asked.is_asking {
            return None;
        }
        asked.is_asking = true;
        Some(if asked.is_silent { BRIEF } else { MOMENT })
    }

    async fn ask_whether_it_takes(&self, address: &Address) -> Option<bool> {
        let asking = self.ask(address, Method::GET, "/v1/status", None, None);
        asking.await.ok().as_ref().and_then(takes)
    }

    /// Send a report as whoever it was made for, and to nobody else. Unless
    /// `is_offered`, it isn't known yet whether the server takes any.
    pub async fn send_report(
        &self,
        account: &str,
        is_offered: bool,
        body: &Value,
    ) -> Result<(), Refusal> {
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
        if !is_offered {
            let takes = self.ask_whether_it_takes(&key.address).await;
            self.0.reports.learn(&key.address, takes);
            match takes {
                Some(true) => {}
                Some(false) => return Err(Refusal::not_offered()),
                None => return Err(Refusal::new("unreachable", UNREACHABLE)),
            }
        }
        let path = "/v1/feedback";
        let request = request(&key.address, Method::POST, path, Some(&key), Some(body));
        let patience = self.0.patience * PATIENCE;
        let sending = self.send_within(
            &key.address,
            Some(&key),
            request,
            ANSWER_LIMIT,
            How::Once(patience),
        );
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
                self.0.reports.learn(&key.address, Some(false));
            }
        }
        let has_picture = !body["screenshot"].is_null();
        answer.map_err(|trouble| refusal(trouble, has_picture))
    }

    /// What no report may say about the community.
    pub fn private_words(&self) -> words::Community {
        let mut known = words::Community::default();
        {
            let state = self.state();
            let attempt = state.attempt.as_ref().map(|attempt| &attempt.server);
            for server in state.server.iter().chain(attempt) {
                known.names.push(server.name.clone());
                known.hosts.push(server.address.host().to_owned());
                known.codes.extend(server.invite.clone());
            }
            if let Some(session) = &state.session {
                known.members.push(session.account.name.clone());
                known.members.push(session.account.id.clone());
            }
        }
        {
            let tried = self.tried();
            known.hosts.extend(tried.hosts.iter().cloned());
            known.names.extend(tried.names.iter().cloned());
        }
        if let Some(key) = self.current_key() {
            self.0.live.add_people(&key, &mut known);
            self.add_words_of_hauls(&key, &mut known);
            self.add_words_of_operations(&key, &mut known);
        }
        known
    }
}
