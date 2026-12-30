//! Telling the server how far the player is with the parts they have claimed.
//!
//! The app does this and not the page, so that a stop ticked on a paired phone
//! counts too, and nothing is sent twice. The plan of the holder is what counts,
//! but not an old copy of it: only what has changed in the plan since it was last
//! settled with the server is the player's doing. For every other stop the server
//! knows best. What was settled is kept in the settings, so all this also holds
//! for what was ticked without a connection or before a restart.
use std::{collections::BTreeMap, time::Duration};

use axum::http::Method;
use serde_json::json;
use tokio::time::Instant;

use super::{Data, Haul, Key, Part, RECHECK, Rest, Stop, Trouble, fingerprint, is_id, unexpected};
use crate::{
    community::Community,
    settings::{self, HaulProgress},
    shared_plan::{Claim, Flown, Progress, SharedPlan, Stops},
};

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
}

/// Whether the player has changed something at these stops.
fn differ(stops: &Stops, settled: &[String]) -> bool {
    let mut stops = stops.iter();
    stops.any(|(place, completed)| *completed != settled.contains(place))
}

/// What to tell the server about these stops. A stop that the plan doesn't have
/// says nothing.
fn wanted(theirs: &[Stop], stops: &Stops, settled: &[String]) -> Vec<bool> {
    let wanted = theirs.iter().map(|stop| {
        let place = &stop.place.id;
        let ours = stops.get(place).copied();
        ours.filter(|completed| *completed != settled.contains(place))
            .unwrap_or(stop.done)
    });
    wanted.collect()
}

fn done(stops: &[Stop]) -> Vec<bool> {
    stops.iter().map(|stop| stop.done).collect()
}

impl Data {
    /// The parts whose progress the server doesn't have yet.
    pub fn unsent<'a>(
        &'a self,
        flown: &'a Flown,
        account: &'a str,
    ) -> impl Iterator<Item = (&'a Claim, &'a Progress)> {
        flown.parts.iter().filter(move |(claim, progress)| {
            let ids = [&claim.id, &claim.part, &claim.claim];
            let over = self.reports.claims.get(claim).is_some_and(|it| it.over);
            claim.server == account
                && ids.iter().all(|id| is_id(id))
                && !over
                && self.is_unsettled(claim, progress)
        })
    }

    fn is_unsettled(&self, claim: &Claim, progress: &Progress) -> bool {
        let settled = self.settled.get(claim);
        let (pickups, deliveries) =
            settled.map_or_else(Default::default, |it| (&*it.pickups, &*it.deliveries));
        differ(&progress.pickups, pickups) || differ(&progress.deliveries, deliveries)
    }

    /// The server knows of all this now.
    fn settle(&mut self, claim: &Claim, progress: &Progress, revision: u64) {
        let done = |stops: &Stops| -> Vec<String> {
            let done = stops.iter().filter(|(_, completed)| **completed);
            done.map(|(place, _)| place.clone()).collect()
        };
        let settled = HaulProgress {
            claim: claim.clone(),
            revision,
            pickups: done(&progress.pickups),
            deliveries: done(&progress.deliveries),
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
            .filter(|it| it.revision <= flown.revision && flown.parts.contains_key(&it.claim));
        data.settled = settled.map(|it| (it.claim.clone(), it)).collect();
    }

    /// Save what is settled, without what isn't in the plan any more.
    pub(super) async fn keep_settled(&self, plan: &SharedPlan) {
        let flown = plan.flown();
        let settled: Vec<HaulProgress> = {
            let mut data = self.0.hauls.data();
            data.settled
                .retain(|claim, _| flown.parts.contains_key(claim));
            if data.settled.values().eq(&data.saved) {
                return;
            }
            data.settled.values().cloned().collect()
        };
        let Some(file) = self.0.settings.clone() else {
            return;
        };
        let saved = settled.clone();
        let save = move || settings::set_haul_progress(&file, settled);
        // If this fails, it is tried again with the next news. Until then, what
        // the player undoes just before a restart wouldn't be sent.
        if let Ok(Ok(())) = tokio::task::spawn_blocking(save).await {
            self.0.hauls.data().saved = saved;
        }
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
            let flown = plan.flown();
            let (at, claim) = {
                let mut data = self.hauls_for(key)?;
                data.hear(heard);
                if heard.is_some_and(|heard| heard.hauls.is_none()) {
                    return None;
                }
                let reports = &data.reports;
                let waiting = data
                    .unsent(&flown, &account)
                    .filter_map(|(claim, progress)| {
                        let report = reports.claims.get(claim);
                        if report.is_some_and(|it| it.refused.as_ref() == Some(progress)) {
                            return None;
                        }
                        let own = report.and_then(|it| it.rest.until);
                        Some((own.max(reports.rest.until), claim))
                    });
                let (at, claim) = waiting.min()?;
                (at, claim.clone())
            };
            if at.is_some_and(|at| at > Instant::now()) {
                return at;
            }
            self.report(key, me, plan, &claim).await;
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
            "" | "signed_out" | "update_required" | "server_outdated" | "rate_limited" => {
                report.rest.failed(None);
                all.failed(trouble.wait());
            }
            _ => {
                report.rest.failed(trouble.wait());
                report.refused = sent;
            }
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
        let flown = |of: &mut Flown| of.parts.remove(claim);
        *sent = flown(&mut plan.flown());
        let haul = self.whole_haul(key, me, &claim.id).await?;
        // By now the plan may say something else, or have lost the mission.
        let mut now = plan.flown();
        let Some(progress) = flown(&mut now) else {
            return Ok(true);
        };
        *sent = Some(progress.clone());
        let (pickups, deliveries) = {
            let Some(mut data) = self.hauls_for(key) else {
                return Ok(true);
            };
            data.learn(&haul, me);
            let ours =
                |part: &&Part| part.id == claim.part && part.claim.as_ref() == Some(&claim.claim);
            let Some(part) = haul.parts.iter().find(ours) else {
                return Ok(false);
            };
            let settled = data.settled.get(claim);
            let (picked_up, delivered) =
                settled.map_or_else(Default::default, |it| (&*it.pickups, &*it.deliveries));
            let pickups = wanted(&part.pickups, &progress.pickups, picked_up);
            let deliveries = wanted(&part.deliveries, &progress.deliveries, delivered);
            if pickups == done(&part.pickups) && deliveries == done(&part.deliveries) {
                // Perhaps by the last try, whose answer got lost.
                data.settle(claim, &progress, now.revision);
                return Ok(true);
            }
            if !haul.is_open() {
                return Ok(false);
            }
            (pickups, deliveries)
        };
        let path = format!("/v1/hauls/{}/parts/{}/progress", claim.id, claim.part);
        let body = json!({"claim": claim.claim, "pickups": pickups, "deliveries": deliveries});
        let answer: Haul = self
            .read(&key.address, Method::PUT, &path, Some(key), Some(&body))
            .await?;
        let answer = answer.checked(me).filter(|haul| haul.id == claim.id);
        let answer = answer.ok_or_else(|| unexpected(&key.address))?;
        if let Some(mut data) = self.hauls_for(key) {
            data.learn(&answer, me);
            data.settle(claim, &progress, now.revision);
        }
        Ok(true)
    }
}
