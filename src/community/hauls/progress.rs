//! Telling the server how far the player is with the parts they have claimed.
//!
//! The app does this and not the page, so that a stop ticked on a paired phone
//! counts too, and nothing is sent twice. The plan of the holder is what counts,
//! but not an old copy of it: only what has changed in the plan since it was last
//! settled with the server is the player's doing. For every other stop the server
//! knows best. What was settled is kept in the settings, so all this also holds
//! for what was ticked without a connection or before a restart.
//!
//! Where the plan still has what was settled, but the server has something else,
//! somebody has marked the stop elsewhere, such as in a browser. The page is told
//! and changes the plan. As soon as the plan says what the server says, or said so
//! for a moment, that is settled, so whatever comes after it is the player's doing
//! again. The page can be a little late: what it takes over isn't the player's
//! doing either, even if the server has already changed its mind.
//!
//! Four things can't be told from the plan, so they are kept there as well: what
//! was sent without an answer, as it may have got there; the last progress of a
//! part whose mission has been removed since; the server's epoch, as another one
//! means that it was restored from a backup and may have lost all of it; and what
//! was finished once but isn't any more, as such a backup may still have it.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use axum::http::Method;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{Data, Haul, Key, RECHECK, Rest, Stop, Trouble, fingerprint, is_id, unexpected};
use crate::{
    community::Community,
    settings::{self, HaulProgress, Places},
    shared_plan::{Changes, Claim, Flown, Progress, SharedPlan, Stops},
};

/// How many parts that have left the plan are remembered, the latest first.
const LEFT_LIMIT: usize = 100;
/// The server hears of a part no more often than this.
pub const REPORT_EVERY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 2_000 });

/// How often in a row to decide again because the haul has changed meanwhile.
const TRIES: u32 = 3;
/// The page writes at once what it is told, but may have to wait for the
/// companion or for another device that changes the plan as well.
const TAKEN_WITHIN: Duration = Duration::from_secs(60);
/// The same for what it isn't told any more when it asks again. It would have
/// written that by then, unless it is on its way.
const TAKEN_LATE: Duration = Duration::from_secs(10);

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

    #[cfg(test)]
    pub fn failures(&self) -> (u32, u32) {
        let failures = self.claims.values().map(|report| report.rest.failures);
        (failures.max().unwrap_or(0), self.rest.failures)
    }

    /// Whoever has left a crew may join it again, and then the claim is the same
    /// as before. So it counts again once the player is seen in that crew.
    pub(super) fn come_back(&mut self, haul: &Haul, me: &str) {
        let is_back = |claim: &Claim| {
            let part = haul.is_open().then(|| haul.part_of(claim)).flatten();
            claim.id == haul.id && part.is_some_and(|part| part.is_crewed_by(me))
        };
        self.claims
            .retain(|claim, report| !(report.over && is_back(claim)));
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

/// What the server has for this place, which a part can have more than once. It
/// is finished once all of them are, as in the plan.
fn done_at(theirs: &[Stop], place: &str) -> Option<bool> {
    let mut there = theirs.iter().filter(|stop| stop.place.id == place);
    let first = there.next()?.done;
    Some(there.fold(first, |all, stop| all && stop.done))
}

/// Whether the server has exactly this for the place. There is nothing to tell it
/// about one that isn't in the part.
fn agrees(theirs: &[Stop], place: &str, completed: bool) -> bool {
    let mut there = theirs.iter().filter(|stop| stop.place.id == place);
    there.all(|stop| stop.done == completed)
}

fn nothing_settled(claim: &Claim, epoch: &str) -> HaulProgress {
    HaulProgress {
        claim: claim.clone(),
        revision: 0,
        epoch: epoch.into(),
        done: Places::default(),
        sending: Places::default(),
        undone: Places::default(),
        left: None,
    }
}

/// What is kept of the stops of one kind.
struct Kept<'a> {
    done: &'a mut BTreeSet<String>,
    sending: &'a mut BTreeSet<String>,
    undone: &'a mut BTreeSet<String>,
}

impl Kept<'_> {
    /// The plan and the server have said the same of this stop.
    fn settle(&mut self, place: &str, completed: bool) {
        // What was sent may have been there for a while.
        let was_sent = self.sending.remove(place);
        if completed {
            self.done.insert(place.into());
            self.undone.remove(place);
        } else if self.done.remove(place) || was_sent {
            self.undone.insert(place.into());
        }
    }

    /// What to tell the server, which has just said what it has. Where that is
    /// something else, it goes into `changed` and counts as being sent.
    fn compare(self, theirs: &[Stop], stops: &Stops, changed: &mut Stops) -> Vec<bool> {
        let mut kept = self;
        // A stop that the plan doesn't have says nothing, and undoes nothing when
        // it comes back.
        for places in [&mut kept.done, &mut kept.sending, &mut kept.undone] {
            places.retain(|place| stops.contains_key(place));
        }
        for (place, completed) in stops {
            // Perhaps by the last try, whose answer got lost.
            if agrees(theirs, place, *completed) {
                kept.settle(place, *completed);
            }
        }
        for stop in theirs {
            let place = &stop.place.id;
            if let Some(ours) = stops.get(place)
                && *ours != stop.done
                && kept.is_ours(place, *ours)
            {
                changed.insert(place.clone(), *ours);
                kept.sending.insert(place.clone());
            }
        }
        let wanted = theirs.iter().map(|stop| changed.get(&stop.place.id));
        let wanted = wanted.zip(theirs);
        wanted
            .map(|(ours, stop)| ours.copied().unwrap_or(stop.done))
            .collect()
    }

    /// Whether what the plan says of this stop is the player's doing, and the
    /// server may not have it.
    fn is_ours(&self, place: &str, completed: bool) -> bool {
        completed != self.done.contains(place) || self.sending.contains(place)
    }
}

/// Pickups and deliveries, always in this order.
fn kinds(kept: &mut HaulProgress) -> [Kept<'_>; 2] {
    let (done, sending, undone) = (&mut kept.done, &mut kept.sending, &mut kept.undone);
    [
        Kept {
            done: &mut done.pickups,
            sending: &mut sending.pickups,
            undone: &mut undone.pickups,
        },
        Kept {
            done: &mut done.deliveries,
            sending: &mut sending.deliveries,
            undone: &mut undone.deliveries,
        },
    ]
}

fn stops_of(progress: &Progress) -> [&Stops; 2] {
    [&progress.pickups, &progress.deliveries]
}

/// What still holds in this epoch. After a restore, the server may have something
/// older for every stop that was ever finished, so there the plan counts.
fn within(kept: &HaulProgress, epoch: &str) -> HaulProgress {
    let mut kept = kept.clone();
    if kept.epoch != epoch {
        kept.epoch = epoch.into();
        for kept in kinds(&mut kept) {
            kept.sending.append(kept.done);
            kept.sending.append(kept.undone);
        }
    }
    kept
}

/// What is kept of a part if the plan is older than that. Then it lacks what has
/// been done since, and still has what has been undone, and neither is news. But
/// a stop that was never known to be finished may not have been sent.
fn before_all_that(mut kept: HaulProgress, progress: &Progress, revision: u64) -> HaulProgress {
    kept.revision = revision;
    kept.left = None;
    for (kept, stops) in kinds(&mut kept).into_iter().zip(stops_of(progress)) {
        let finished = |place: &String| stops.get(place) == Some(&true);
        kept.done.append(kept.undone);
        kept.done.retain(finished);
        kept.sending.retain(finished);
    }
    kept
}

/// What the page was told that somebody has marked elsewhere, until it has written
/// that into the plan, and how long it may take for that.
#[derive(Default)]
pub struct Offers(BTreeMap<(Claim, usize, String), (bool, Instant)>);

impl Offers {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The page asks again, and is about to be told what still counts.
    fn ask(&mut self) {
        let late = Instant::now() + TAKEN_LATE;
        for (_, until) in self.0.values_mut() {
            *until = late.min(*until);
        }
    }

    fn make(&mut self, claim: &Claim, kind: usize, place: &str, completed: bool) {
        let offer = (completed, Instant::now() + TAKEN_WITHIN);
        self.0.insert((claim.clone(), kind, place.into()), offer);
    }

    fn end(&mut self) {
        let now = Instant::now();
        self.0.retain(|_, (_, until)| now < *until);
    }

    /// Whether this is what the page was told to write.
    fn take(&mut self, claim: &Claim, kind: usize, place: &str, completed: bool) -> bool {
        let stop = (claim.clone(), kind, place.to_owned());
        let is_it = self.0.get(&stop).is_some_and(|it| it.0 == completed);
        if is_it {
            self.0.remove(&stop);
        }
        is_it
    }
}

/// What the server is told about a part.
struct Sending {
    body: Value,
    /// What the plan said when that was decided, and in which revision.
    progress: Progress,
    revision: u64,
    /// The stops where the server has something else until then.
    changed: Progress,
}

enum Decision {
    /// The server has all of it.
    Settled,
    Send(Sending),
    /// The part isn't the player's to report on any more.
    Over,
}

/// Stops of a part that somebody has marked on another device or in a browser.
#[derive(Serialize)]
pub struct Elsewhere {
    id: String,
    part: String,
    claim: String,
    pickups: Stops,
    deliveries: Stops,
}

impl Data {
    /// Note what has been taken out of the plan before the server knew of it, and
    /// what the plan and the server say alike. Forget everything else that isn't
    /// in the plan. Returns what is.
    pub fn note_plan(&mut self, plan: &SharedPlan) -> Flown {
        let (flown, Changes { left, turned }) = plan.take_changes();
        self.offers.end();
        // How a part was when it came back.
        let back = |claim: &Claim| {
            let now = flown.parts.get(claim)?;
            Some(turned.get(claim).unwrap_or(now))
        };
        for (claim, left) in left {
            let back = back(&claim);
            if back.is_some_and(|back| *back != left.progress) {
                // It may have come back from an old copy, which undoes nothing.
                self.settled.remove(&claim);
                continue;
            }
            self.agree(&claim, &left.progress, Some(&left.turned), left.revision);
            let is_news = || !self.is_over(&claim) && self.is_unsettled(&claim, &left.progress);
            if back.is_none() && is_news() {
                let kept = self.settled.entry(claim.clone());
                let kept = kept.or_insert_with(|| nothing_settled(&claim, ""));
                kept.revision = left.revision;
                kept.left = Some(left.progress);
            }
        }
        self.settled
            .retain(|claim, kept| match (back(claim), kept.left.take()) {
                (None, None) => false,
                (None, left) => {
                    kept.left = left;
                    true
                }
                (Some(_), None) => true,
                (Some(back), Some(left)) => *back == left,
            });
        for (claim, progress) in &flown.parts {
            self.agree(claim, progress, turned.get(claim), flown.revision);
        }
        let left = self.settled.values().filter(|kept| kept.left.is_some());
        let mut left: Vec<_> = left.map(|it| (it.revision, it.claim.clone())).collect();
        left.sort();
        for (_, claim) in left.iter().rev().skip(LEFT_LIMIT) {
            self.settled.remove(claim);
        }
        flown
    }

    /// The same as `agree` for news about one haul.
    pub fn agree_on(&mut self, haul: &str, flown: &Flown) {
        let parts = flown.parts.iter().filter(|(claim, _)| claim.id == haul);
        for (claim, progress) in parts {
            self.agree(claim, progress, None, flown.revision);
        }
    }

    /// Settle every stop where the plan says what the server says, or said so for
    /// a moment: `turned` has what stops first turned into since the last time.
    /// The server needn't be asked for that. But where something is being sent,
    /// only its answer can tell what it has.
    fn agree(
        &mut self,
        claim: &Claim,
        progress: &Progress,
        turned: Option<&Progress>,
        revision: u64,
    ) {
        let is_ours = self.account.as_ref() == Some(&claim.server) && !self.is_over(claim);
        let Some(epoch) = self.epoch.as_ref().filter(|_| is_ours) else {
            return;
        };
        let before = self.settled.get(claim).cloned();
        let before = before.unwrap_or_else(|| nothing_settled(claim, epoch));
        let haul = self.whole.get(&claim.id).filter(|it| it.epoch == *epoch);
        let part = haul.and_then(|haul| haul.part_of(claim));
        let theirs = part.map(|part| [&part.pickups, &part.deliveries]);
        let mut kept = before.clone();
        for (kind, mut kept) in kinds(&mut kept).into_iter().enumerate() {
            for (place, now) in stops_of(progress)[kind] {
                if kept.sending.contains(place) {
                    continue;
                }
                let first = turned.and_then(|turned| stops_of(turned)[kind].get(place));
                for said in first.into_iter().chain([now]) {
                    let is_told = theirs.is_some_and(|it| agrees(it[kind], place, *said));
                    if self.offers.take(claim, kind, place, *said) || is_told {
                        kept.settle(place, *said);
                    }
                }
            }
        }
        if kept != before {
            kept.revision = revision;
            self.settled.insert(claim.clone(), kept);
        }
    }

    /// What somebody has marked elsewhere in the parts in the plan. The page is
    /// expected to write it there.
    pub fn elsewhere(&mut self, flown: &Flown, account: &str) -> Vec<Elsewhere> {
        self.offers.ask();
        let mut all = Vec::new();
        for (claim, progress) in &flown.parts {
            if claim.server != account || self.is_over(claim) {
                continue;
            }
            let haul = self.whole.get(&claim.id);
            let haul = haul.filter(|haul| self.epoch.as_ref() == Some(&haul.epoch));
            let Some((haul, part)) = haul.and_then(|haul| Some((haul, haul.part_of(claim)?)))
            else {
                continue;
            };
            let kept = self.settled.get(claim).cloned();
            let mut kept = kept.unwrap_or_else(|| nothing_settled(claim, &haul.epoch));
            if kept.epoch != haul.epoch {
                continue;
            }
            let marked = |kept: Kept, theirs: &[Stop], stops: &Stops| -> Stops {
                let stops = stops
                    .iter()
                    .filter(|(place, now)| !kept.is_ours(place, **now));
                let marked = stops.filter_map(|(place, now)| {
                    let theirs = done_at(theirs, place).filter(|theirs| theirs != now)?;
                    Some((place.clone(), theirs))
                });
                marked.collect()
            };
            let [pickups, deliveries] = kinds(&mut kept);
            let pickups = marked(pickups, &part.pickups, &progress.pickups);
            let deliveries = marked(deliveries, &part.deliveries, &progress.deliveries);
            for (kind, stops) in [&pickups, &deliveries].into_iter().enumerate() {
                for (place, completed) in stops {
                    self.offers.make(claim, kind, place, *completed);
                }
            }
            if !pickups.is_empty() || !deliveries.is_empty() {
                all.push(Elsewhere {
                    id: claim.id.clone(),
                    part: claim.part.clone(),
                    claim: claim.claim.clone(),
                    pickups,
                    deliveries,
                });
            }
        }
        all
    }

    /// A claim is over for the player, and so is what was settled of it, unless
    /// they may get it back: whoever has left a crew can join it again, and the
    /// plan they still have must not undo what the others have done since.
    fn forget(&mut self, claim: &Claim, me: &str, haul: Option<&Haul>) {
        let may_return = haul.is_some_and(|haul| {
            let mut parts = haul.parts.iter();
            let part = parts.find(|part| part.id == claim.part);
            haul.is_open()
                && part.is_some_and(|part| {
                    part.crew.is_some() && part.holder.is_some() && !part.is_held_by(me)
                })
        });
        // Nothing is kept of a mission that has left the plan.
        let is_left = |kept: &HaulProgress| kept.left.is_some();
        if !may_return || self.settled.get(claim).is_some_and(is_left) {
            self.settled.remove(claim);
        }
    }

    /// The player has given a part of this haul back, freed it or left its crew,
    /// so there is nothing more to say about claims that it doesn't have for them
    /// any more.
    pub fn give_back(&mut self, plan: &SharedPlan, key: &Key, me: &str, haul: &Haul) {
        let flown = self.note_plan(plan);
        let account = fingerprint(&key.address, me);
        let claims = flown.parts.keys().chain(self.settled.keys());
        let over: BTreeSet<Claim> = claims
            .filter(|claim| claim.server == account && claim.id == haul.id)
            .filter(|claim| haul.part_of(claim).is_none())
            .cloned()
            .collect();
        for claim in over {
            self.forget(&claim, me, Some(haul));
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
        let kept = self.settled.get(claim);
        if kept.is_some_and(|it| it.left.is_some()) {
            return true;
        }
        let mut kept = kept.map_or_else(
            || nothing_settled(claim, ""),
            |kept| within(kept, self.epoch.as_ref().unwrap_or(&kept.epoch)),
        );
        let mut all = kinds(&mut kept).into_iter().zip(stops_of(progress));
        all.any(|(kept, stops)| stops.iter().any(|(place, now)| kept.is_ours(place, *now)))
    }

    /// Whether the server should be asked for this haul only to learn its epoch, or
    /// what it has in this one. It may have been restored from a backup while
    /// nobody was signed in.
    fn is_unchecked(&self, claim: &Claim) -> bool {
        let is_old = |kept: &HaulProgress| self.epoch.as_ref() != Some(&kept.epoch);
        let kept = self.settled.get(claim);
        kept.is_some_and(|kept| !self.is_epoch_sure || is_old(kept))
    }

    /// How far the player is with this part, and in which revision of the plan.
    fn plan_of(&mut self, claim: &Claim, plan: &SharedPlan) -> Option<(Progress, u64)> {
        let mut flown = self.note_plan(plan);
        let left = || self.settled.get(claim)?.left.clone();
        Some((flown.parts.remove(claim).or_else(left)?, flown.revision))
    }

    /// What to tell the server, which has just been asked for this haul. That is
    /// noted as being sent.
    fn decide(&mut self, haul: Haul, claim: &Claim, progress: Progress, revision: u64) -> Decision {
        // Something newer may have come while this was on its way.
        let known = self.whole.get(&haul.id);
        let known = known.filter(|it| it.epoch == haul.epoch && it.version > haul.version);
        let haul = known.cloned().unwrap_or(haul);
        let Some(part) = haul.part_of(claim) else {
            return Decision::Over;
        };
        let kept = self.settled.get(claim);
        let mut kept = kept.map_or_else(
            || nothing_settled(claim, &haul.epoch),
            |kept| within(kept, &haul.epoch),
        );
        kept.revision = revision;
        let mut changed = Progress::default();
        let [pickups, deliveries] = kinds(&mut kept);
        let (stops, changes) = (&progress.pickups, &mut changed.pickups);
        let pickups = pickups.compare(&part.pickups, stops, changes);
        let (stops, changes) = (&progress.deliveries, &mut changed.deliveries);
        let deliveries = deliveries.compare(&part.deliveries, stops, changes);
        let is_settled = changed == Progress::default();
        if !is_settled && !haul.is_open() {
            return Decision::Over;
        }
        self.settled.insert(claim.clone(), kept);
        let sending = Sending {
            body: json!({"claim": claim.claim, "version": haul.version, "pickups": pickups,
                "deliveries": deliveries}),
            progress,
            changed,
            revision,
        };
        if is_settled {
            self.settle(claim, &sending);
            return Decision::Settled;
        }
        Decision::Send(sending)
    }

    /// The server has taken this, and may have changed again since.
    fn answered(&mut self, claim: &Claim, sent: &Sending, plan: &SharedPlan) {
        let flown = self.note_plan(plan);
        self.settle(claim, sent);
        self.agree_on(&claim.id, &flown);
    }

    /// The server has got all of this. Whether the plan still says so is another
    /// matter.
    fn settle(&mut self, claim: &Claim, sent: &Sending) {
        let Some(kept) = self.settled.get_mut(claim) else {
            return;
        };
        if kept.left.as_ref() == Some(&sent.progress) {
            // That was the last there was to say.
            self.settled.remove(claim);
            return;
        }
        kept.revision = kept.revision.max(sent.revision);
        for (mut kept, changed) in kinds(kept).into_iter().zip(stops_of(&sent.changed)) {
            for (place, completed) in changed {
                kept.settle(place, *completed);
            }
        }
    }
}

impl Community {
    /// Read what was settled before this start. The plan may be an older one by
    /// now.
    pub(super) fn remember_settled(&self, plan: &SharedPlan) {
        let flown = plan.flown();
        let file = self.0.settings.as_deref();
        let settled = file.map(settings::haul_progress).unwrap_or_default();
        let mut data = self.0.hauls.data();
        data.saved.clone_from(&settled);
        let settled = settled
            .into_iter()
            .map(|it| match flown.parts.get(&it.claim) {
                Some(older) if it.revision > flown.revision => {
                    before_all_that(it, older, flown.revision)
                }
                _ => it,
            });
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
                    let haul = data.whole.get(&claim.id).cloned();
                    data.forget(claim, me, haul.as_ref());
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
            // Somebody else is busy with this haul, which is nothing to do with others.
            "haul_changed" => report.rest.failed(None),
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
            // Of a haul that is closed or gone, nothing can come back.
            let haul = data.whole.get(&claim.id).cloned();
            let haul = haul.filter(|_| trouble.code() == "part_taken");
            data.forget(claim, me, haul.as_ref());
        }
    }

    /// Bring the server in line with the plan. Returns whether the part is still
    /// the player's to report on.
    async fn bring_up(
        &self,
        key: &Key,
        me: &str,
        plan: &SharedPlan,
        claim: &Claim,
        sent: &mut Option<Progress>,
    ) -> Result<bool, Trouble> {
        let mut tries = 1;
        loop {
            let trying = self.try_to_bring_up(key, me, plan, claim, sent, true);
            let answer = trying.await;
            match answer.as_ref().map_err(Trouble::code) {
                Err("haul_changed") if tries < TRIES => tries += 1,
                Err("haul_closed") => {
                    // Perhaps by somebody who has marked the same.
                    let looking = self.try_to_bring_up(key, me, plan, claim, sent, false);
                    return match looking.await {
                        Ok(false) => answer,
                        other => other,
                    };
                }
                _ => return answer,
            }
        }
    }

    /// What the server has is asked first: another device of the player may have
    /// told it something, or somebody may have freed the part and claimed it. It
    /// refuses what was decided by an older version of the haul.
    async fn try_to_bring_up(
        &self,
        key: &Key,
        me: &str,
        plan: &SharedPlan,
        claim: &Claim,
        sent: &mut Option<Progress>,
        may_send: bool,
    ) -> Result<bool, Trouble> {
        if let Some(mut data) = self.hauls_for(key) {
            *sent = data.plan_of(claim, plan).map(|(progress, _)| progress);
        }
        let haul = self.whole_haul(key, me, &claim.id).await?;
        let sending = {
            let Some(mut data) = self.hauls_for(key) else {
                return Ok(true);
            };
            data.learn(&haul, me, Some(plan));
            // By now the plan may say something else, or have lost the mission.
            let Some((progress, revision)) = data.plan_of(claim, plan) else {
                return Ok(true);
            };
            *sent = Some(progress.clone());
            match data.decide(haul, claim, progress, revision) {
                Decision::Settled => return Ok(true),
                Decision::Send(sending) if may_send => sending,
                Decision::Send(_) | Decision::Over => return Ok(false),
            }
        };
        // Should the answer get lost, this may be all that is left to know that
        // the server can have it, even after a restart.
        self.keep_settled().await;
        let path = format!("/v1/hauls/{}/parts/{}/progress", claim.id, claim.part);
        let answer: Haul = self
            .read(
                &key.address,
                Method::PUT,
                &path,
                Some(key),
                Some(&sending.body),
            )
            .await?;
        let answer = answer.checked(me).filter(|haul| haul.id == claim.id);
        let answer = answer.ok_or_else(|| unexpected(&key.address))?;
        if let Some(mut data) = self.hauls_for(key) {
            data.learn(&answer, me, Some(plan));
            data.answered(claim, &sending, plan);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
