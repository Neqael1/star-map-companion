//! Telling the server how far the player is with the parts they have claimed.
//!
//! The app does this and not the page, so that a stop ticked on a paired phone
//! counts too, and nothing is sent twice. The plan of the holder is what counts,
//! but not an old copy of it: only what has changed in the plan since it was last
//! settled with the server is the player's doing. For every other stop the server
//! knows best. What was settled is kept in the settings, so all this also holds
//! for what was ticked without a connection or before a restart.
//!
//! Three things can't be told from the plan, so they are kept there as well: what
//! was sent without an answer, as it may have got there; the last progress of a
//! part whose mission has been removed since; and the server's epoch, as another
//! one means that it was restored from a backup and may have lost all of it.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use axum::http::Method;
use serde_json::json;
use tokio::time::Instant;

use super::{Data, Haul, Key, Part, RECHECK, Rest, Stop, Trouble, fingerprint, is_id, unexpected};
use crate::{
    community::Community,
    settings::{self, HaulProgress, Places},
    shared_plan::{Claim, Flown, Progress, SharedPlan, Stops},
};

/// How many parts that have left the plan are remembered, the latest first.
const LEFT_LIMIT: usize = 100;
/// The server hears of a part no more often than this.
pub const REPORT_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 2_000 });

/// How it went so far with one claim.
#[derive(Default)]
struct Report {
    rest: Rest,
    /// The part is somebody else's by now, or the haul is closed or gone.
    over: bool,
    /// The server doesn't take this, and wouldn't if it were sent again.
    refused: Option<Progress>,
}

#[derive(Default)]
pub struct Reports {
    claims: BTreeMap<Claim, Report>,
    /// How often the server has been restored since the player signed in, and
    /// until when that is reason to wait.
    restores: Rest,
    /// For all of them, after something that has nothing to do with the claim.
    rest: Rest,
}

impl Reports {
    /// There is a new connection, so there is no need to wait any longer.
    pub fn retry(&mut self) {
        self.rest = Rest::default();
        for report in self.claims.values_mut() {
            report.rest = Rest::default();
        }
    }

    /// The server was restored, so nothing it said still has to be so. One that
    /// claims it all the time must not keep the app busy.
    pub fn start_over(&mut self) {
        self.claims.clear();
        if self.restores.failures > 0 {
            self.restores.failed(None);
        } else {
            self.restores.failures = 1;
        }
    }
}

/// Whether the server may have something else at these stops than the player.
fn differ(stops: &Stops, settled: &BTreeSet<String>, sending: &BTreeSet<String>) -> bool {
    stops
        .iter()
        .any(|(place, completed)| *completed != settled.contains(place) || sending.contains(place))
}

/// What to tell the server about these stops. A stop that the plan doesn't have
/// says nothing.
fn wanted(
    theirs: &[Stop],
    stops: &Stops,
    settled: &BTreeSet<String>,
    sending: &BTreeSet<String>,
) -> Vec<bool> {
    let wanted = theirs.iter().map(|stop| {
        let place = &stop.place.id;
        let ours = stops.get(place).copied();
        ours.filter(|completed| *completed != settled.contains(place) || sending.contains(place))
            .unwrap_or(stop.done)
    });
    wanted.collect()
}

/// The places where the server is about to be told something else.
fn changing<'a>(theirs: &'a [Stop], wanted: &'a [bool]) -> impl Iterator<Item = String> + 'a {
    let stops = theirs.iter().zip(wanted);
    let stops = stops.filter(|(stop, wanted)| stop.done != **wanted);
    stops.map(|(stop, _)| stop.place.id.clone())
}

fn nothing_settled(claim: &Claim) -> HaulProgress {
    HaulProgress {
        claim: claim.clone(),
        revision: 0,
        epoch: String::new(),
        done: Places::default(),
        sending: Places::default(),
        left: None,
    }
}

fn done(stops: &[Stop]) -> Vec<bool> {
    stops.iter().map(|stop| stop.done).collect()
}

impl Data {
    /// Note what has been taken out of the plan before the server knew of it, and
    /// forget everything else that isn't in the plan. Returns what is.
    pub fn note_plan(&mut self, plan: &SharedPlan) -> Flown {
        let (flown, left) = plan.take_left();
        for (claim, left) in left {
            if let Some(back) = flown.parts.get(&claim) {
                // It may have come back from an old copy, which undoes nothing.
                if *back != left.progress {
                    self.settled.remove(&claim);
                }
            } else if !self.is_over(&claim) && self.is_unsettled(&claim, &left.progress) {
                let kept = self.settled.entry(claim.clone());
                let kept = kept.or_insert_with(|| nothing_settled(&claim));
                kept.revision = left.revision;
                kept.left = Some(left.progress);
            }
        }
        self.settled.retain(
            |claim, kept| match (flown.parts.get(claim), kept.left.take()) {
                (None, None) => false,
                (None, left) => {
                    kept.left = left;
                    true
                }
                (Some(_), None) => true,
                (Some(back), Some(left)) => *back == left,
            },
        );
        let left = self.settled.values().filter(|kept| kept.left.is_some());
        let mut left: Vec<_> = left.map(|it| (it.revision, it.claim.clone())).collect();
        left.sort();
        for (_, claim) in left.iter().rev().skip(LEFT_LIMIT) {
            self.settled.remove(claim);
        }
        flown
    }

    /// The player has freed a part of this haul, so there is nothing more to say
    /// about claims that it doesn't have any more.
    pub fn give_back(&mut self, plan: &SharedPlan, account: &str, haul: &Haul) {
        let flown = self.note_plan(plan);
        let has = |claim: &Claim| {
            let mut parts = haul.parts.iter();
            parts.any(|part| part.id == claim.part && part.claim.as_ref() == Some(&claim.claim))
        };
        let claims = flown.parts.keys().chain(self.settled.keys());
        let over: BTreeSet<Claim> = claims
            .filter(|claim| claim.server == account && claim.id == haul.id && !has(claim))
            .cloned()
            .collect();
        for claim in over {
            self.settled.remove(&claim);
            self.reports.claims.entry(claim).or_default().over = true;
        }
    }

    /// All parts to report on for an account, whether the plan still has them or
    /// not.
    fn flying<'a>(
        &'a self,
        flown: &'a Flown,
        account: &'a str,
    ) -> impl Iterator<Item = (&'a Claim, &'a Progress)> {
        let left = self.settled.iter();
        let left = left.filter_map(|(claim, kept)| Some((claim, kept.left.as_ref()?)));
        let all = flown.parts.iter().chain(left);
        all.filter(move |(claim, _)| {
            let ids = [&claim.id, &claim.part, &claim.claim];
            claim.server == account && ids.iter().all(|id| is_id(id)) && !self.is_over(claim)
        })
    }

    /// The parts whose progress the server doesn't have yet.
    pub fn unsent<'a>(
        &'a self,
        flown: &'a Flown,
        account: &'a str,
    ) -> impl Iterator<Item = (&'a Claim, &'a Progress)> {
        self.flying(flown, account)
            .filter(|(claim, progress)| self.is_unsettled(claim, progress))
    }

    fn is_over(&self, claim: &Claim) -> bool {
        self.reports.claims.get(claim).is_some_and(|it| it.over)
    }

    fn is_unsettled(&self, claim: &Claim, progress: &Progress) -> bool {
        let nothing = Places::default();
        let kept = self.settled.get(claim);
        if kept.is_some_and(|it| it.left.is_some()) {
            return true;
        }
        let kept = kept.filter(|it| self.epoch.as_ref().is_none_or(|epoch| *epoch == it.epoch));
        let (done, sending) = kept.map_or((&nothing, &nothing), |it| (&it.done, &it.sending));
        differ(&progress.pickups, &done.pickups, &sending.pickups)
            || differ(&progress.deliveries, &done.deliveries, &sending.deliveries)
    }

    /// Whether the server should be asked for this haul only to learn its epoch.
    /// It may have been restored from a backup while nobody was signed in.
    fn is_unchecked(&self, claim: &Claim) -> bool {
        !self.is_epoch_sure && self.settled.contains_key(claim)
    }

    /// The server knows of all this now, in this epoch.
    fn settle(&mut self, claim: &Claim, progress: &Progress, revision: u64, epoch: &str) {
        let done = |stops: &Stops| -> BTreeSet<String> {
            let done = stops.iter().filter(|(_, completed)| **completed);
            done.map(|(place, _)| place.clone()).collect()
        };
        let before = self.settled.remove(claim).and_then(|kept| kept.left);
        let left = match before {
            // That was the last there was to say.
            Some(left) if left == *progress => return,
            left => left,
        };
        let settled = HaulProgress {
            claim: claim.clone(),
            revision,
            epoch: epoch.into(),
            done: Places {
                pickups: done(&progress.pickups),
                deliveries: done(&progress.deliveries),
            },
            sending: Places::default(),
            left,
        };
        self.settled.insert(claim.clone(), settled);
    }
}

impl Community {
    /// Read what was settled before this start. If the plan is an older one by
    /// now, what it lacks hasn't been undone by the player.
    pub(super) fn remember_settled(&self, plan: &SharedPlan) {
        let flown = plan.flown();
        let file = self.0.settings.as_deref();
        let settled = file.map(settings::haul_progress).unwrap_or_default();
        let mut data = self.0.hauls.data();
        data.saved.clone_from(&settled);
        let settled = settled
            .into_iter()
            .filter(|it| it.revision <= flown.revision || !flown.parts.contains_key(&it.claim));
        data.settled = settled.map(|it| (it.claim.clone(), it)).collect();
        data.note_plan(plan);
    }

    /// Save what is settled and what is still to be sent.
    pub async fn keep_settled(&self) {
        let Some(plan) = self.0.hauls.plan.get() else {
            return;
        };
        // What is being written goes on even if whoever wanted it is gone.
        let saving = self.0.hauls.saving.clone().lock_owned().await;
        let settled: Vec<HaulProgress> = {
            let mut data = self.0.hauls.data();
            data.note_plan(plan);
            if data.settled.values().eq(&data.saved) {
                return;
            }
            data.settled.values().cloned().collect()
        };
        let Some(file) = self.0.settings.clone() else {
            return;
        };
        let community = self.clone();
        let save = move || {
            let _saving = saving;
            // If this fails, it is tried again with the next news.
            if settings::set_haul_progress(&file, settled.clone()).is_ok() {
                community.0.hauls.data().saved = settled;
            }
        };
        let _ = tokio::task::spawn_blocking(save).await;
    }

    /// The player leaves for good, and so do the parts that aren't even in the
    /// plan any more: those of this account, or all of them.
    pub async fn forget_left(&self, account: Option<&str>) {
        let Some(plan) = self.0.hauls.plan.get() else {
            return;
        };
        {
            let mut data = self.0.hauls.data();
            data.note_plan(plan);
            data.settled.retain(|claim, kept| {
                kept.left.is_none() || account.is_some_and(|it| it != claim.server)
            });
        }
        self.keep_settled().await;
    }

    /// Tell the server everything it doesn't know yet, one part after the other.
    /// Returns when to look again if nothing changes until then.
    pub(super) async fn report_progress(
        &self,
        key: &Key,
        me: &str,
        plan: &SharedPlan,
    ) -> Option<Instant> {
        let account = fingerprint(&key.address, me);
        loop {
            let heard = self.0.live.heard(key);
            let (at, claim) = {
                let mut data = self.hauls_for(key)?;
                let flown = data.note_plan(plan);
                data.hear(heard);
                if heard.is_some_and(|heard| heard.hauls.is_none()) {
                    return None;
                }
                let reports = &data.reports;
                let waiting = data
                    .flying(&flown, &account)
                    .filter(|(claim, progress)| {
                        data.is_unsettled(claim, progress) || data.is_unchecked(claim)
                    })
                    .filter_map(|(claim, progress)| {
                        let report = reports.claims.get(claim);
                        if report.is_some_and(|it| it.refused.as_ref() == Some(progress)) {
                            return None;
                        }
                        let own = report.and_then(|it| it.rest.until);
                        let all = reports.rest.until.max(reports.restores.until);
                        Some((own.max(all), claim))
                    });
                let (at, claim) = waiting.min()?;
                (at, claim.clone())
            };
            if at.is_some_and(|at| at > Instant::now()) {
                return at;
            }
            self.report(key, me, plan, &claim).await;
            self.keep_settled().await;
        }
    }

    async fn report(&self, key: &Key, me: &str, plan: &SharedPlan, claim: &Claim) {
        let mut sent = None;
        let answer = self.bring_up(key, me, plan, claim, &mut sent).await;
        let supported = (self.0.live.heard(key)).is_some_and(|heard| heard.hauls.is_some());
        let Some(mut data) = self.hauls_for(key) else {
            return;
        };
        let data = &mut *data;
        let all = &mut data.reports.rest;
        let report = data.reports.claims.entry(claim.clone()).or_default();
        let trouble = match answer {
            Ok(still_ours) => {
                *all = Rest::default();
                report.over = !still_ours;
                report.rest = Rest {
                    failures: 0,
                    until: Some(Instant::now() + REPORT_EVERY),
                };
                if !still_ours {
                    data.settled.remove(claim);
                }
                return;
            }
            Err(trouble) => trouble,
        };
        match trouble.code() {
            "part_taken" | "haul_closed" => {
                report.over = true;
                data.dirty = true;
            }
            "not_found" if supported => report.over = true,
            // A server from before there were hauls would say so of each of them.
            "not_found" => report.rest.failed(Some(RECHECK)),
            // It wouldn't take the same another time either.
            "bad_request" | "not_allowed" => {
                report.rest.failed(None);
                report.refused = sent;
                // Nobody can change it any more.
                let is_left = |kept: &HaulProgress| kept.left.is_some();
                report.over = data.settled.get(claim).is_some_and(is_left);
            }
            _ => {
                report.rest.failed(None);
                all.failed(trouble.wait());
            }
        }
        if report.over {
            data.settled.remove(claim);
        }
    }

    /// Bring the server in line with the plan. Returns whether the part is still
    /// the player's to report on. What the server has is asked first: another
    /// computer of the player may have told it something, or somebody may have
    /// freed the part and claimed it.
    async fn bring_up(
        &self,
        key: &Key,
        me: &str,
        plan: &SharedPlan,
        claim: &Claim,
        sent: &mut Option<Progress>,
    ) -> Result<bool, Trouble> {
        let now = |data: &mut Data| {
            let mut flown = data.note_plan(plan);
            let left = || data.settled.get(claim)?.left.clone();
            Some((flown.parts.remove(claim).or_else(left)?, flown.revision))
        };
        *sent = (self.hauls_for(key)).and_then(|mut data| Some(now(&mut data)?.0));
        let haul = self.whole_haul(key, me, &claim.id).await?;
        let (progress, revision, pickups, deliveries) = {
            let Some(mut data) = self.hauls_for(key) else {
                return Ok(true);
            };
            data.learn(&haul, me);
            // By now the plan may say something else, or have lost the mission.
            let Some((progress, revision)) = now(&mut data) else {
                return Ok(true);
            };
            *sent = Some(progress.clone());
            let ours =
                |part: &&Part| part.id == claim.part && part.claim.as_ref() == Some(&claim.claim);
            let Some(part) = haul.parts.iter().find(ours) else {
                return Ok(false);
            };
            let known = data.settled.get(claim).cloned();
            let mut known = known.unwrap_or_else(|| nothing_settled(claim));
            if haul.epoch != known.epoch {
                known = HaulProgress {
                    left: known.left,
                    ..nothing_settled(claim)
                };
            }
            let (done_then, sending) = (&known.done, &known.sending);
            let pickups = wanted(
                &part.pickups,
                &progress.pickups,
                &done_then.pickups,
                &sending.pickups,
            );
            let deliveries = wanted(
                &part.deliveries,
                &progress.deliveries,
                &done_then.deliveries,
                &sending.deliveries,
            );
            if pickups == done(&part.pickups) && deliveries == done(&part.deliveries) {
                // Perhaps by the last try, whose answer got lost.
                data.settle(claim, &progress, revision, &haul.epoch);
                return Ok(true);
            }
            if !haul.is_open() {
                return Ok(false);
            }
            known.revision = revision;
            known.epoch.clone_from(&haul.epoch);
            let sending = &mut known.sending;
            sending.pickups.extend(changing(&part.pickups, &pickups));
            sending
                .deliveries
                .extend(changing(&part.deliveries, &deliveries));
            data.settled.insert(claim.clone(), known);
            (progress, revision, pickups, deliveries)
        };
        // Should the answer get lost, this may be all that is left to know that
        // the server can have it, even after a restart.
        self.keep_settled().await;
        let path = format!("/v1/hauls/{}/parts/{}/progress", claim.id, claim.part);
        let body = json!({"claim": claim.claim, "pickups": pickups, "deliveries": deliveries});
        let answer: Haul = self
            .read(&key.address, Method::PUT, &path, Some(key), Some(&body))
            .await?;
        let answer = answer.checked(me).filter(|haul| haul.id == claim.id);
        let answer = answer.ok_or_else(|| unexpected(&key.address))?;
        if let Some(mut data) = self.hauls_for(key) {
            data.learn(&answer, me);
            data.note_plan(plan);
            data.settle(claim, &progress, revision, &answer.epoch);
        }
        Ok(true)
    }
}
