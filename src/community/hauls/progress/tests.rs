//! Marks in the plan and elsewhere in every order that can come about, without a
//! network or a clock.

use super::*;
use crate::community::Address;

const PLACES: [&str; 4] = ["everus", "arc-l1", "lorville", "baijini"];

/// The same numbers each time, so that a failure can be looked into.
struct Chance(u64);

impl Chance {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % limit
    }
}

/// What the app is doing with the server.
enum Step {
    Idle,
    /// The haul has been asked for, and this is on its way back.
    Asked(Box<Haul>),
    Sent(Sending),
    /// It got there, and this is on its way back.
    Answered(Sending, Box<Haul>),
}

/// The app, its page, the server, and somebody with a browser.
struct World {
    data: Data,
    plan: SharedPlan,
    claim: Claim,
    /// What the server has, and what it had when a backup was made.
    haul: Haul,
    backup: Haul,
    step: Step,
    /// What the page was told and hasn't written yet.
    told: BTreeMap<usize, bool>,
    /// What the plan has in each trip.
    done: Vec<[bool; 4]>,
}

fn key() -> Key {
    let address = Address("http://127.0.0.1:1".into());
    Key::new(address, "0123456789abcdef").unwrap()
}

fn haul() -> Haul {
    let stop = |place: &str| json!({"place": {"id": place, "name": place}, "cargo": [], "boxes": [], "done": false});
    let haul = json!({"epoch": "e0", "id": "h1", "version": 1, "title": "Haul", "note": null,
        "contract": null, "poster": null, "posted_at": 1, "closed_at": null, "outcome": null,
        "parts": [{"id": "p1", "holder": {"id": "a1", "name": "Mira"}, "claim": "c1",
            "pickups": [stop(PLACES[0]), stop(PLACES[1])],
            "deliveries": [stop(PLACES[2]), stop(PLACES[3])]}]});
    serde_json::from_value(haul).unwrap()
}

fn stops(haul: &Haul) -> [bool; 4] {
    let part = &haul.parts[0];
    let mut stops = part.pickups.iter().chain(&part.deliveries);
    [(); 4].map(|()| stops.next().unwrap().done)
}

impl World {
    fn new(trips: usize) -> Self {
        let mut world = Self {
            data: Data::default(),
            plan: SharedPlan::load(None),
            claim: Claim {
                server: fingerprint(&key().address, "a1"),
                id: "h1".into(),
                part: "p1".into(),
                claim: "c1".into(),
            },
            haul: haul(),
            backup: haul(),
            step: Step::Idle,
            told: BTreeMap::new(),
            done: vec![[false; 4]; trips],
        };
        world.data.follow(Some(&key()));
        world.write();
        world
    }

    fn write(&self) {
        let missions = self.done.iter().map(|done| {
            let stop = |at: usize| json!({"location": PLACES[at], "completed": done[at]});
            json!({"haul": self.claim, "pickups": [stop(0), stop(1)],
                "deliveries": [stop(2), stop(3)]})
        });
        let missions: Vec<_> = missions.collect();
        self.plan.set(json!({ "missions": missions }));
    }

    fn planned(&self) -> [bool; 4] {
        [0, 1, 2, 3].map(|at| self.done.iter().all(|done| done[at]))
    }

    fn mark(&mut self, at: usize, done: bool) {
        for trip in &mut self.done {
            trip[at] = done;
        }
        self.write();
    }

    /// The player ticks a stop in one of the trips, or takes that back. Returns
    /// what that makes of the part, if anything.
    fn tick_in(&mut self, trip: usize, at: usize) -> Option<bool> {
        let before = self.planned()[at];
        self.told.remove(&at);
        self.done[trip][at] = !self.done[trip][at];
        self.write();
        let now = self.planned()[at];
        (now != before).then_some(now)
    }

    /// The same in all of them.
    fn tick(&mut self, at: usize) -> bool {
        let done = !self.planned()[at];
        // The page doesn't write over what has been done since it asked.
        self.told.remove(&at);
        self.mark(at, done);
        done
    }

    /// Somebody marks a stop in a browser.
    fn browse(&mut self, at: usize) -> bool {
        let part = &mut self.haul.parts[0];
        let stop = part.pickups.iter_mut().chain(&mut part.deliveries).nth(at);
        let stop = stop.unwrap();
        stop.done = !stop.done;
        self.haul.version += 1;
        stop.done
    }

    /// The page asks what was marked elsewhere, with nothing on its way.
    fn ask(&mut self) {
        self.data.note_plan(&self.plan);
        self.data.offers.clear();
        self.ask_again();
    }

    fn ask_again(&mut self) {
        let flown = self.data.note_plan(&self.plan);
        let account = self.claim.server.clone();
        self.told.clear();
        for part in self.data.elsewhere(&flown, &account) {
            for (place, done) in part.pickups.into_iter().chain(part.deliveries) {
                let at = PLACES.iter().position(|it| *it == place).unwrap();
                self.told.insert(at, done);
            }
        }
    }

    fn take_over(&mut self) {
        for (at, done) in std::mem::take(&mut self.told) {
            self.mark(at, done);
        }
    }

    fn hear(&mut self) {
        let haul = self.haul.clone();
        self.data.learn(&haul, "a1", Some(&self.plan));
    }

    /// Whether the app knows what the server has now.
    fn is_known(&self) -> bool {
        let known = self.data.whole.get("h1");
        known.is_some_and(|known| known.version == self.haul.version)
    }

    /// Whether the page may be about to write this stop. If the player does the
    /// same just then, nothing tells one from the other.
    fn is_offered(&self, at: usize) -> bool {
        let mut offers = self.data.offers.0.keys();
        offers.any(|(_, _, place)| place == PLACES[at])
    }

    /// Whether the last thing said about this stop is still on its way.
    fn is_sent(&self, at: usize) -> bool {
        let mut kept = self.data.settled.values();
        kept.any(|kept| {
            let sending = kept.sending.pickups.iter().chain(&kept.sending.deliveries);
            sending.into_iter().any(|place| place == PLACES[at])
        })
    }

    /// Go on with telling the server. Returns whether there is something to do.
    fn go_on(&mut self, is_lost: bool) -> bool {
        self.step = match std::mem::replace(&mut self.step, Step::Idle) {
            Step::Idle => {
                let flown = self.data.note_plan(&self.plan);
                let progress = &flown.parts[&self.claim];
                let data = &self.data;
                if !data.is_unsettled(&self.claim, progress) && !data.is_unchecked(&self.claim) {
                    return false;
                }
                Step::Asked(Box::new(self.haul.clone()))
            }
            Step::Asked(haul) => {
                self.data.learn(&haul, "a1", Some(&self.plan));
                let (progress, revision) = self.data.plan_of(&self.claim, &self.plan).unwrap();
                match self.data.decide(*haul, &self.claim, progress, revision) {
                    Decision::Settled => Step::Idle,
                    Decision::Send(sending) => Step::Sent(sending),
                    Decision::Over => panic!("it is still the player's"),
                }
            }
            Step::Sent(sending) if sending.body["version"] != self.haul.version => Step::Idle,
            Step::Sent(sending) => {
                let part = &mut self.haul.parts[0];
                for (key, stops) in [
                    ("pickups", &mut part.pickups),
                    ("deliveries", &mut part.deliveries),
                ] {
                    for (at, stop) in stops.iter_mut().enumerate() {
                        stop.done = sending.body[key][at].as_bool().unwrap();
                    }
                }
                self.haul.version += 1;
                if is_lost {
                    Step::Idle
                } else {
                    Step::Answered(sending, Box::new(self.haul.clone()))
                }
            }
            Step::Answered(sending, haul) => {
                self.data.learn(&haul, "a1", Some(&self.plan));
                self.data.answered(&self.claim, &sending, &self.plan);
                Step::Idle
            }
        };
        true
    }

    /// Only what is in the settings is left.
    fn restart(&mut self) {
        self.data.note_plan(&self.plan);
        let settled: Vec<_> = self.data.settled.values().collect();
        let settled: Vec<HaulProgress> = serde_json::from_value(json!(settled)).unwrap();
        self.data = Data::default();
        self.data.follow(Some(&key()));
        let settled = settled.into_iter().map(|it| (it.claim.clone(), it));
        self.data.settled = settled.collect();
        self.step = Step::Idle;
        self.told.clear();
    }

    /// The server is as it was in the backup.
    fn restore(&mut self) {
        let epoch = format!("{}+", self.haul.epoch);
        self.haul = self.backup.clone();
        self.haul.epoch = epoch;
        // What was on its way goes nowhere.
        self.step = Step::Idle;
        // The live connection breaks.
        self.data.is_epoch_sure = false;
    }

    /// Everything is connected, and nobody does anything any more.
    fn come_to_rest(&mut self) {
        for _ in 0..10 {
            self.hear();
            let steps = (0..100).take_while(|_| self.go_on(false)).count();
            assert!(steps < 100, "the server is told over and over");
            self.ask();
            if self.told.is_empty() {
                assert_eq!(self.planned(), stops(&self.haul));
                return;
            }
            self.take_over();
        }
        panic!("it goes back and forth");
    }
}

/// Whether a stop has been touched, and what it was then.
type Last = [Option<bool>; 4];

fn play(seed: u64, trips: usize, may_be_restored: bool) {
    let mut chance = Chance(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut world = World::new(trips);
    // Those that only the player has ever touched, whatever backup comes back.
    let mut owned = [false; 4];
    for round in 0..6 {
        let before = world.planned();
        let (mut ticked, mut browsed): (Last, Last) = ([None; 4], [None; 4]);
        // What the player did last, knowing what the server had.
        let mut last: Last = [None; 4];
        for _ in 0..chance.below(40) {
            let at = chance.below(4);
            let is_known = world.is_known() && !world.is_offered(at) && !world.is_sent(at);
            match chance.below(if may_be_restored { 20 } else { 18 }) {
                0..2 => {
                    ticked[at] = Some(world.tick(at));
                    last[at] = ticked[at].filter(|_| is_known);
                }
                2 => {
                    ticked[at] = world.tick_in(chance.below(trips), at).or(ticked[at]);
                    last[at] = None;
                }
                // The last one is the player's alone.
                3..6 if at < 3 => {
                    browsed[at] = Some(world.browse(at));
                    last[at] = None;
                }
                3..6 => {}
                6..8 => world.ask(),
                8..10 => world.take_over(),
                10..12 => world.hear(),
                12..17 => {
                    let is_lost = chance.below(4) == 0;
                    world.go_on(is_lost);
                }
                17 => world.restart(),
                18 => world.backup = world.haul.clone(),
                _ => world.restore(),
            }
        }
        world.come_to_rest();
        let after = world.planned();
        for at in 0..4 {
            let what = format!("seed {seed}, trips {trips}, round {round}, stop {at}");
            let expected = match (ticked[at], browsed[at]) {
                (None, None) => before[at],
                (Some(done), None) | (None, Some(done)) => done,
                (Some(_), Some(_)) => last[at].unwrap_or(after[at]),
            };
            if at == 3 {
                owned[at] = ticked[at].unwrap_or(owned[at]);
                assert_eq!(after[at], owned[at], "{what}");
            } else if !may_be_restored {
                assert_eq!(after[at], expected, "{what}");
            }
        }
    }
}

#[test]
fn in_whatever_order_things_happen_both_sides_end_up_the_same() {
    for seed in 0..600 {
        play(seed, 1 + seed as usize % 2, false);
    }
}

#[test]
fn a_restored_backup_never_undoes_what_the_player_did() {
    for seed in 0..600 {
        play(seed, 1 + seed as usize % 2, true);
    }
}

#[test]
fn a_stop_ticked_as_it_was_marked_elsewhere_is_settled_without_asking() {
    let mut world = World::new(1);
    world.browse(0);
    world.hear();
    assert!(world.tick(0));
    assert!(!world.go_on(false), "the server has it");
    // An older plan can be told by that.
    let revision = world.plan.flown().revision;
    assert_eq!(world.data.settled[&world.claim].revision, revision);
    world.tick(0);
    world.come_to_rest();
    assert_eq!(stops(&world.haul), [false; 4]);
}

#[test]
fn what_the_page_writes_late_is_not_the_players_doing() {
    let mut world = World::new(1);
    world.browse(0);
    world.hear();
    world.ask();
    let told = world.told.clone();
    world.browse(0);
    world.hear();
    // It asks once more while the first answer is still on its way to the plan.
    world.ask_again();
    assert!(world.told.is_empty());
    world.told = told;
    world.take_over();
    assert!(!world.go_on(false));
    world.come_to_rest();
    assert_eq!(world.planned(), [false; 4]);
}

#[test]
fn what_the_page_was_told_does_not_count_for_ever() {
    let mut world = World::new(1);
    let mut offers = |asks_again: bool, passed: Duration| {
        world.browse(0);
        world.hear();
        world.ask_again();
        world.browse(0);
        world.hear();
        if asks_again {
            world.ask_again();
        }
        for (_, until) in world.data.offers.0.values_mut() {
            *until = until.checked_sub(passed).unwrap();
        }
        world.data.note_plan(&world.plan);
        !world.data.offers.0.is_empty()
    };
    let moment = Duration::from_secs(5);
    assert!(offers(false, TAKEN_WITHIN - TAKEN_LATE - moment));
    assert!(!offers(false, TAKEN_WITHIN));
    assert!(offers(true, Duration::ZERO));
    assert!(!offers(true, TAKEN_LATE));
}

#[test]
fn a_mark_that_the_backup_lacks_is_sent_once_the_plan_has_it() {
    let mut world = World::new(1);
    world.browse(0);
    world.hear();
    world.ask();
    world.restore();
    world.hear();
    world.take_over();
    world.come_to_rest();
    assert_eq!(stops(&world.haul), [true, false, false, false]);
}

#[test]
fn a_place_that_a_part_has_twice_is_marked_once_all_of_it_is() {
    let mut world = World::new(1);
    let part = &mut world.haul.parts[0];
    part.pickups[1].place = part.pickups[0].place.clone();
    world.browse(1);
    world.hear();
    world.ask();
    assert!(world.told.is_empty());
    world.browse(0);
    world.hear();
    world.ask();
    assert_eq!(world.told, BTreeMap::from([(0, true)]));
    world.take_over();
    world.browse(1);
    world.hear();
    world.ask();
    assert_eq!(world.told, BTreeMap::from([(0, false)]));
    world.take_over();
    world.ask();
    assert!(world.told.is_empty() && !world.go_on(false));
    // The player's word is for both of them.
    world.tick(0);
    while world.go_on(false) {}
    assert_eq!(stops(&world.haul), [true, true, false, false]);
}

#[test]
fn an_answer_that_is_older_than_the_news_settles_what_both_say_now() {
    let mut world = World::new(1);
    world.tick(0);
    for _ in 0..3 {
        world.go_on(false);
    }
    // It got there, but both have taken it back before the answer comes.
    world.tick(0);
    world.browse(0);
    world.hear();
    world.go_on(false);
    assert!(!world.go_on(false));
    // So this is news again.
    assert!(world.tick(0));
    world.come_to_rest();
    assert!(stops(&world.haul)[0]);
}

#[test]
fn a_stop_that_was_missing_undoes_nothing_when_it_comes_back() {
    let mut world = World::new(1);
    world.tick(0);
    world.come_to_rest();
    // Without it, something else is told.
    world
        .plan
        .set(json!({"missions": [{"haul": world.claim, "pickups": [],
        "deliveries": [{"location": PLACES[2], "completed": true}]}]}));
    while world.go_on(false) {}
    assert_eq!(stops(&world.haul), [true, false, true, false]);
    world.done[0] = [false, false, true, false];
    world.write();
    assert!(!world.go_on(false));
    world.ask();
    assert_eq!(world.told, BTreeMap::from([(0, true)]));
}

#[test]
fn a_mission_that_was_put_back_goes_on_as_it_was() {
    let mut world = World::new(1);
    world.tick(0);
    world.come_to_rest();
    // Nobody knows what the server has, and all of it happens before anything
    // here can look.
    world.restart();
    world.plan.set(json!({"missions": []}));
    world.write();
    world.tick(0);
    world.come_to_rest();
    assert_eq!(stops(&world.haul), [false; 4]);
}

#[test]
fn only_what_is_undone_now_is_kept_as_undone() {
    let mut world = World::new(1);
    for undone in [None, Some(PLACES[0]), None] {
        world.tick(0);
        world.come_to_rest();
        let kept = &world.data.settled[&world.claim].undone.pickups;
        assert_eq!(kept.iter().next().map(String::as_str), undone);
    }
}
