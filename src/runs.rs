//! Splits missions into runs for a ship that can't carry them all at once.
//!
//! A run is one shipload: its missions fit aboard together, so its stops can be
//! flown in any order. (A longer trip that unloads before it loads more is what
//! [`routing::plan_with_cargo`] plans, and it seldom needs a second run.)

use std::collections::HashMap;

use serde::Serialize;

use crate::routing::{
    self, Cargo, ExactOrders, NO_ROUTE, Network, Objective, OrderSearch, Random, Score,
};

/// Most missions split by trying every way, with [`routing::EXACT_OBJECTIVES`].
const EXACT_MISSIONS: usize = 10;
/// Placements tried while looking for one run less.
const PACKING_STEPS: usize = 200_000;
/// Stops looked at while moving missions between runs, per stop to be planned.
const SEARCH_STEPS_PER_STOP: usize = 500_000;
/// Most missions moved at once in that search.
const MAX_MOVED: usize = 8;
/// Splits found by the search that are then planned in full.
const FINALISTS: usize = 6;

/// A mission as the ship sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shipment {
    /// Its pending objectives, in ascending order.
    pub objectives: Vec<usize>,
    /// SCU of it on the ship now.
    pub aboard: u32,
}

/// Everything to be split, as passed to [`split`].
#[derive(Debug, Clone, Copy)]
pub struct Freight<'a> {
    pub objectives: &'a [Objective],
    /// SCU each objective adds to the ship. See [`Cargo::changes`].
    pub changes: &'a [i64],
    /// Objectives may only depend on others of the same mission.
    pub missions: &'a [Shipment],
    /// Most SCU the ship can carry.
    pub capacity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Runs {
    /// Mission indices of each run, ascending, in the order the runs are flown.
    pub runs: Vec<Vec<usize>>,
    /// Missions that need more space than the ship has, even alone.
    pub too_large: Vec<usize>,
}

/// Splits missions into as few runs as can be found, then the cheapest ones to
/// fly one after another. Missions without anything to do are left out.
///
/// All missions with cargo aboard are in the first run. If they need more than
/// the ship has together, nothing that takes space is added to them, and only
/// [`routing::plan_with_cargo`] can tell whether some order still works.
///
/// Every run is taken to be planned on its own, from where the one before it
/// ended, and to start without anything left over from other runs. The result
/// is optimal through [`EXACT_MISSIONS`] missions with together at most
/// [`routing::EXACT_OBJECTIVES`] objectives. Beyond that, a bounded search is
/// used, whose number of runs may not be the smallest in rare tight cases.
pub fn split(
    network: &Network,
    start: usize,
    end: Option<usize>,
    freight: &Freight,
) -> Result<Runs, String> {
    let loads: Vec<_> = freight.missions.iter().map(|m| freight.load(m)).collect();
    let capacity = i64::from(freight.capacity);
    let (missions, too_large): (Vec<_>, Vec<_>) = (0..freight.missions.len())
        .filter(|&i| !freight.missions[i].objectives.is_empty() || freight.missions[i].aboard > 0)
        .partition(|&i| loads[i] <= capacity);

    let mut planner = Planner {
        network,
        start,
        end,
        freight,
        loads,
        missions,
        planned: HashMap::new(),
    };
    let runs = planner.split()?;
    Ok(Runs { runs, too_large })
}

impl Freight<'_> {
    /// Space a mission needs once everything of it is aboard.
    fn load(&self, mission: &Shipment) -> i64 {
        let collected = mission.objectives.iter().map(|&i| self.changes[i].max(0));
        i64::from(mission.aboard) + collected.sum::<i64>()
    }
}

/// Cost, jumps and distinct visits, in order of importance.
type RunScore = (u64, usize, usize);

fn sum(a: RunScore, b: RunScore) -> RunScore {
    (a.0 + b.0, a.1 + b.1, a.2 + b.2)
}

struct Planner<'a> {
    network: &'a Network,
    start: usize,
    end: Option<usize>,
    freight: &'a Freight<'a>,
    /// Space needed by each mission of the freight.
    loads: Vec<i64>,
    /// The missions to split, ascending. Those that are too large are left out.
    missions: Vec<usize>,
    /// Score and last node of runs planned earlier, by start, requested end and
    /// missions.
    planned: HashMap<RunKey, PlannedRun>,
}

type RunKey = (usize, Option<usize>, Vec<usize>);
/// Score of a run and the node where it leaves the ship.
type PlannedRun = (RunScore, usize);

impl Planner<'_> {
    fn split(&mut self) -> Result<Vec<Vec<usize>>, String> {
        let capacity = i64::from(self.freight.capacity);
        let load: i64 = self.missions.iter().map(|&i| self.loads[i]).sum();
        let mut missions = self.missions.iter();
        // One run is always both the fewest and the cheapest.
        if load <= capacity || missions.all(|&i| self.loads[i] == 0 || self.is_aboard(i)) {
            let all = std::mem::take(&mut self.missions);
            return Ok(if all.is_empty() { vec![] } else { vec![all] });
        }
        let objectives: usize = self
            .missions
            .iter()
            .map(|&i| self.freight.missions[i].objectives.len())
            .sum();
        if self.missions.len() <= EXACT_MISSIONS && objectives <= routing::EXACT_OBJECTIVES {
            self.exact_split()
        } else {
            self.large_split()
        }
    }

    fn is_aboard(&self, mission: usize) -> bool {
        self.freight.missions[mission].aboard > 0
    }

    /// The objectives of some missions, renumbered from 0 as in a request with
    /// only those missions, and what each does to the load.
    fn objectives(&self, missions: &[usize]) -> (Vec<Objective>, Vec<i64>) {
        let mut objectives = Vec::new();
        let mut changes = Vec::new();
        for &mission in missions {
            let numbers = &self.freight.missions[mission].objectives;
            let first = objectives.len();
            for &i in numbers {
                let objective = &self.freight.objectives[i];
                let requires = objective.requires.iter();
                objectives.push(Objective {
                    node: objective.node,
                    requires: requires
                        .filter_map(|prior| numbers.binary_search(prior).ok())
                        .map(|position| first + position)
                        .collect(),
                });
                changes.push(self.freight.changes[i]);
            }
        }
        (objectives, changes)
    }

    /// Plans one run, for its score and the node where it leaves the ship.
    fn plan_run(
        &mut self,
        start: usize,
        end: Option<usize>,
        missions: &[usize],
    ) -> Result<PlannedRun, String> {
        let key = (start, end, missions.to_vec());
        if let Some(&planned) = self.planned.get(&key) {
            return Ok(planned);
        }
        let (objectives, changes) = self.objectives(missions);
        let aboard = missions.iter().map(|&i| self.freight.missions[i].aboard);
        let cargo = Cargo {
            capacity: self.freight.capacity,
            aboard: aboard.map(i64::from).sum(),
            changes,
        };
        let (route, _) = routing::plan_with_cargo(self.network, start, &objectives, end, &cargo)?;
        let end_path = route.end_leg.iter().map(|leg| &leg.path);
        let paths = route.legs.iter().map(|leg| &leg.path).chain(end_path);
        let visits = paths.clone().filter(|path| path.len() > 1).count();
        let stop = paths.last().and_then(|path| path.last());
        let score = (u64::from(route.total_cost), route.total_jumps, visits);
        let planned = (score, stop.copied().unwrap_or(start));
        self.planned.insert(key, planned);
        Ok(planned)
    }

    /// Plans runs one after another, each from where the last one ended.
    fn plan_runs(&mut self, runs: &[Vec<usize>]) -> Result<RunScore, String> {
        let mut from = self.start;
        let mut total = (0, 0, 0);
        for (i, run) in runs.iter().enumerate() {
            let end = self.end.filter(|_| i + 1 == runs.len());
            let (score, stop) = self.plan_run(from, end, run)?;
            total = sum(total, score);
            from = stop;
        }
        Ok(total)
    }

    /// Tries every way to split a few missions. Sets of missions are bit masks
    /// of positions in `missions`.
    fn exact_split(&mut self) -> Result<Vec<Vec<usize>>, String> {
        let capacity = i64::from(self.freight.capacity);
        let missions = self.missions.clone();
        let all = (1usize << missions.len()) - 1;
        let members = |set: usize| -> Vec<usize> {
            let bits = (0..missions.len()).filter(|bit| set & (1 << bit) != 0);
            bits.map(|bit| missions[bit]).collect()
        };
        let load = |set: usize| members(set).iter().map(|&i| self.loads[i]).sum::<i64>();
        let loads: Vec<i64> = (0..=all).map(load).collect();
        let aboard = (0..missions.len())
            .filter(|&bit| self.is_aboard(missions[bit]))
            .fold(0, |set, bit| set | 1 << bit);

        let (objectives, changes) = self.objectives(&missions);
        let mut stops = vec![0usize; all + 1];
        let mut first = 0;
        for (bit, &mission) in missions.iter().enumerate() {
            let count = self.freight.missions[mission].objectives.len();
            for (set, stops) in stops.iter_mut().enumerate() {
                if set & (1 << bit) != 0 {
                    *stops |= ((1 << count) - 1) << first;
                }
            }
            first += count;
        }
        debug_assert_eq!(changes.len(), first);

        // The best way to have done a set of missions and be at a node: runs
        // and score so far, then the set and node before the last run.
        type Step = ((usize, RunScore), usize, usize);
        let mut best: Vec<HashMap<usize, Step>> = vec![HashMap::new(); all + 1];
        best[0].insert(self.start, ((0, (0, 0, 0)), 0, self.start));
        // Runs from each node, for every set of missions, open and with the
        // requested end. One table of orders holds the orders of all subsets.
        let mut planned: HashMap<usize, Vec<[Option<PlannedRun>; 2]>> = HashMap::new();
        let distance = self.network.distances();
        let last_end = self.end;
        let plan_from = |node: usize| {
            let orders = ExactOrders::new(node, &objectives, distance, None);
            let finish = |stops: usize, end: Option<usize>| {
                if stops == 0 {
                    return Some(((0, 0, 0), node));
                }
                let (last, score) = orders.finish(stops, &objectives, distance, end)?;
                Some((score, end.unwrap_or(objectives[last].node)))
            };
            let sets = stops.iter();
            sets.map(|&stops| [finish(stops, None), finish(stops, last_end)])
                .collect()
        };
        // The final leg only counts for the last run.
        let mut finished: Option<(Step, usize)> = None;
        for done in 0..all {
            let mut nodes: Vec<_> = best[done]
                .iter()
                .map(|(&node, step)| (node, step.0))
                .collect();
            nodes.sort_unstable();
            for (node, (runs, score)) in nodes {
                let rest = all & !done;
                let mut run = rest;
                while run != 0 {
                    let fits = if done == 0 {
                        run & aboard == aboard && loads[run] <= capacity.max(loads[aboard])
                    } else {
                        loads[run] <= capacity
                    };
                    if fits {
                        let planned = if loads[run] <= capacity {
                            planned.entry(node).or_insert_with(|| plan_from(node))[run]
                                [usize::from(run == rest)]
                        } else {
                            let end = self.end.filter(|_| run == rest);
                            self.plan_run(node, end, &members(run)).ok()
                        };
                        if let Some((added, stop)) = planned {
                            let step = ((runs + 1, sum(score, added)), done, node);
                            if run == rest {
                                if finished.is_none_or(|(old, _)| step < old) {
                                    finished = Some((step, stop));
                                }
                            } else {
                                let old = best[done | run].entry(stop).or_insert(step);
                                *old = step.min(*old);
                            }
                        }
                    }
                    run = (run - 1) & rest;
                }
            }
        }

        let ((_, mut before, mut node), _) = finished.ok_or(NO_ROUTE)?;
        let mut after = all;
        let mut runs = Vec::new();
        loop {
            runs.push(members(after & !before));
            if before == 0 {
                break;
            }
            let (_, earlier, earlier_node) = best[before][&node];
            (after, before, node) = (before, earlier, earlier_node);
        }
        runs.reverse();
        Ok(runs)
    }

    /// Packs the missions into few runs, then looks for the cheapest way to
    /// divide them, and plans the most promising ones in full.
    fn large_split(&mut self) -> Result<Vec<Vec<usize>>, String> {
        let (objectives, _) = self.objectives(&self.missions);
        let mut first = 0;
        let stops: Vec<Vec<usize>> = self
            .missions
            .iter()
            .map(|&i| {
                let start = first;
                first += self.freight.missions[i].objectives.len();
                (start..first).collect()
            })
            .collect();
        let distance = self.network.distances();
        let search = RunSearch {
            orders: OrderSearch::new(self.start, &objectives, distance, self.end)
                .ok_or(NO_ROUTE)?,
            end: objectives.len() + 1,
            mission_of: (0..stops.len())
                .flat_map(|mission| stops[mission].iter().map(move |_| mission))
                .collect(),
            stops,
            loads: self.missions.iter().map(|&i| self.loads[i]).collect(),
            aboard: self.missions.iter().map(|&i| self.is_aboard(i)).collect(),
            capacity: i64::from(self.freight.capacity),
        };
        let mut best: Option<(RunScore, Vec<Vec<usize>>)> = None;
        let mut problem = NO_ROUTE.to_string();
        for run_of in search.finalists() {
            let mut runs = vec![Vec::new(); 1 + run_of.iter().max().unwrap_or(&0)];
            for (&mission, run) in self.missions.iter().zip(run_of) {
                runs[run].push(mission);
            }
            match self.plan_runs(&runs) {
                Ok(score) if best.as_ref().is_none_or(|(old, _)| score < *old) => {
                    best = Some((score, runs));
                }
                Ok(_) => {}
                Err(error) => problem = error,
            }
        }
        best.map(|(_, runs)| runs).ok_or(problem)
    }
}

/// A search over ways to divide missions into a fixed number of runs. Missions
/// are numbered as they are in [`Planner::missions`].
struct RunSearch {
    orders: OrderSearch,
    /// The place in `orders` after the last run.
    end: usize,
    /// Consecutive objectives of each mission.
    stops: Vec<Vec<usize>>,
    /// The mission of each objective.
    mission_of: Vec<usize>,
    loads: Vec<i64>,
    aboard: Vec<bool>,
    capacity: i64,
}

/// One way to divide the missions, with an order for the stops of each run.
#[derive(Clone)]
struct Division {
    runs: Vec<Vec<usize>>,
    run_of: Vec<usize>,
    room: Vec<i64>,
}

/// A mission that is being moved belongs to no run.
const NO_RUN: usize = usize::MAX;

impl RunSearch {
    /// Repeatedly takes some missions out and puts each into the run where it
    /// is cheapest, as in [`OrderSearch::ruin_and_recreate`]. Returns the run of
    /// each mission for the best few divisions found, best first.
    fn finalists(&self) -> Vec<Vec<usize>> {
        let count = self.loads.len();
        let mut random = Random::new();
        let mut work = 0;
        let mut current = self.first_division(&mut work);
        let mut current_score = self.score(&current);
        let mut best_score = current_score;
        let mut finalists = vec![(current_score, current.run_of.clone())];
        let fixed = usize::from(self.aboard.contains(&true));
        let budget = SEARCH_STEPS_PER_STOP * self.mission_of.len();
        let tolerance_step = best_score / 10 / budget as Score;
        let mut trial = current.clone();

        while work < budget {
            work += self.end + self.loads.len();
            trial.clone_from(&current);
            let movable = trial.runs.len() - fixed;
            if movable > 1 && random.below(16) == 0 {
                let (a, b) = (random.below(movable), random.below(movable));
                trial.swap_runs(fixed + a, fixed + b);
            } else {
                let moved = self.take_out(&mut trial, &mut random);
                if !self.put_back(&mut trial, moved, &mut random, &mut work) {
                    continue;
                }
            }

            let score = self.score(&trial);
            let tolerance = tolerance_step * budget.saturating_sub(work) as Score;
            if score > current_score && score >= best_score + tolerance {
                continue;
            }
            std::mem::swap(&mut current, &mut trial);
            current_score = score;
            if let Some(unused) =
                (0..current.runs.len()).find(|&run| !current.run_of.contains(&run))
            {
                // One run less beats every division so far.
                current.remove_run(unused);
                finalists.clear();
                best_score = score;
            }
            best_score = best_score.min(score);
            let last = finalists.last().filter(|_| finalists.len() == FINALISTS);
            if last.is_none_or(|(worst, _)| score < *worst) {
                let known = finalists
                    .iter()
                    .position(|(_, run_of)| *run_of == current.run_of);
                match known {
                    Some(i) => finalists[i].0 = finalists[i].0.min(score),
                    None => finalists.push((score, current.run_of.clone())),
                }
                finalists.sort_by_key(|&(score, _)| score);
                finalists.truncate(FINALISTS);
            }
        }
        debug_assert!(finalists.iter().all(|(_, run_of)| run_of.len() == count));
        finalists.into_iter().map(|(_, run_of)| run_of).collect()
    }

    /// Puts every mission into the run that [`pack`] picked for it.
    fn first_division(&self, work: &mut usize) -> Division {
        let run_of = self.pack();
        let runs = 1 + run_of.iter().max().unwrap_or(&0);
        let mut division = Division {
            runs: vec![Vec::new(); runs],
            run_of: vec![NO_RUN; run_of.len()],
            room: vec![self.capacity; runs],
        };
        for (mission, run) in run_of.into_iter().enumerate() {
            let (_, line) = self.placement(&division, run, mission, work);
            self.place(&mut division, run, mission, line);
        }
        division
    }

    /// A run for each mission, so that few runs are used and all fit. Missions
    /// with cargo aboard are in the first one, whether they fit or not.
    fn pack(&self) -> Vec<usize> {
        let mut run_of = vec![0; self.loads.len()];
        let aboard = (0..self.loads.len()).filter(|&i| self.aboard[i]);
        let aboard: Vec<i64> = aboard.map(|i| self.loads[i]).collect();
        let mut rooms = Vec::new();
        if !aboard.is_empty() {
            rooms.push((self.capacity - aboard.iter().sum::<i64>()).max(0));
        }
        let mut items: Vec<_> = (0..self.loads.len())
            .filter(|&i| !self.aboard[i] && self.loads[i] > 0)
            .collect();
        items.sort_by_key(|&i| std::cmp::Reverse(self.loads[i]));
        let loads: Vec<_> = items.iter().map(|&i| self.loads[i]).collect();

        // Largest first, each where it leaves the least space.
        let mut best = Vec::new();
        let mut left = rooms.clone();
        for &load in &loads {
            let tightest = (0..left.len())
                .filter(|&run| left[run] >= load)
                .min_by_key(|&run| left[run]);
            let run = tightest.unwrap_or_else(|| {
                left.push(self.capacity);
                left.len() - 1
            });
            left[run] -= load;
            best.push(run);
        }
        // Then try to do with one run less, for as long as that works.
        let mut runs = left.len();
        while runs > rooms.len().max(1) {
            let mut left = rooms.clone();
            left.resize(runs - 1, self.capacity);
            let mut packed = Vec::new();
            if !pack_rest(&loads, 0, &mut left, &mut packed, &mut { PACKING_STEPS }) {
                break;
            }
            best = packed;
            runs -= 1;
        }
        for (item, run) in items.into_iter().zip(best) {
            run_of[item] = run;
        }
        run_of
    }

    /// Takes out random missions, or some with stops close to each other in the
    /// current order.
    fn take_out(&self, division: &mut Division, random: &mut Random) -> Vec<usize> {
        let count = self.loads.len();
        let size = 1 + random.below(count.min(MAX_MOVED));
        let mut moved = Vec::with_capacity(size);
        if random.below(2) == 0 {
            let line: Vec<_> = division.runs.iter().flatten().copied().collect();
            let first = random.below(line.len());
            for &stop in line[first..].iter().chain(&line[..first]) {
                let mission = self.mission_of[stop];
                if moved.len() < size && !moved.contains(&mission) {
                    moved.push(mission);
                }
            }
        } else {
            while moved.len() < size {
                let mission = random.below(count);
                if !moved.contains(&mission) {
                    moved.push(mission);
                }
            }
        }
        for &mission in &moved {
            let run = std::mem::replace(&mut division.run_of[mission], NO_RUN);
            division.room[run] += self.loads[mission];
            division.runs[run].retain(|stop| !self.stops[mission].contains(stop));
        }
        moved
    }

    /// Puts each mission where it adds least, and tells if all have found space.
    fn put_back(
        &self,
        division: &mut Division,
        mut moved: Vec<usize>,
        random: &mut Random,
        work: &mut usize,
    ) -> bool {
        for i in (1..moved.len()).rev() {
            moved.swap(i, random.below(i + 1));
        }
        // Large missions are hard to place last.
        if random.below(2) == 0 {
            moved.sort_by_key(|&mission| std::cmp::Reverse(self.loads[mission]));
        }
        // What is aboard can't wait for a later run, and has its space first.
        moved.sort_by_key(|&mission| !self.aboard[mission]);
        for mission in moved {
            let runs = if self.aboard[mission] {
                1
            } else {
                division.runs.len()
            };
            let best = (0..runs)
                .filter(|&run| {
                    let load = self.loads[mission];
                    load == 0 || self.aboard[mission] || division.room[run] >= load
                })
                .map(|run| (self.placement(division, run, mission, work), run))
                .min_by_key(|&((added, _), run)| (added, run));
            let Some(((_, line), run)) = best else {
                return false;
            };
            self.place(division, run, mission, line);
        }
        true
    }

    /// The order of a run with one more mission, and the score this adds.
    fn placement(
        &self,
        division: &Division,
        run: usize,
        mission: usize,
        work: &mut usize,
    ) -> (Score, Vec<usize>) {
        let stops = &self.stops[mission];
        let earlier = division.runs[..run].iter().rev().find_map(|run| run.last());
        let later = division.runs[run + 1..].iter().find_map(|run| run.first());
        let mut line = Vec::with_capacity(division.runs[run].len() + stops.len() + 2);
        line.push(earlier.copied().unwrap_or(self.end - 1));
        line.extend_from_slice(&division.runs[run]);
        line.push(later.copied().unwrap_or(self.end));

        // Placing deliveries first often finds better places for the pickups.
        let mut reversed = line.clone();
        let added = self.insert(&mut line, stops.iter());
        let added_reversed = self.insert(&mut reversed, stops.iter().rev());
        *work += 2 * line.len() * stops.len();
        if added_reversed < added {
            (added_reversed, reversed)
        } else {
            (added, line)
        }
    }

    fn insert<'a>(&self, line: &mut Vec<usize>, stops: impl Iterator<Item = &'a usize>) -> Score {
        let mut present = 0u128;
        stops
            .map(|&stop| {
                let (position, added) = self.orders.cheapest_position(line, present, stop);
                line.insert(position, stop);
                present |= 1 << stop;
                added
            })
            .sum()
    }

    /// Adds a mission to a run, with the bracketed order from `placement`.
    fn place(&self, division: &mut Division, run: usize, mission: usize, line: Vec<usize>) {
        division.runs[run].clear();
        division.runs[run].extend_from_slice(&line[1..line.len() - 1]);
        division.run_of[mission] = run;
        division.room[run] -= self.loads[mission];
    }

    /// Score of flying all runs, each from the last stop of the one before it.
    fn score(&self, division: &Division) -> Score {
        let mut from = self.end - 1;
        let mut total = 0;
        for &to in division.runs.iter().flatten().chain([&self.end]) {
            total += self.orders.leg(from, to);
            from = to;
        }
        total
    }
}

impl Division {
    fn swap_runs(&mut self, a: usize, b: usize) {
        self.runs.swap(a, b);
        self.room.swap(a, b);
        for run in &mut self.run_of {
            if *run == a {
                *run = b;
            } else if *run == b {
                *run = a;
            }
        }
    }

    fn remove_run(&mut self, unused: usize) {
        self.runs.remove(unused);
        self.room.remove(unused);
        for run in &mut self.run_of {
            *run -= usize::from(*run > unused);
        }
    }
}

/// Finds a room for each of the `loads`, which are sorted largest first, unless
/// it runs out of `steps`. Loads before `packed.len()` already have theirs, and
/// those equal to the last one only try rooms from `lowest` on, as trading
/// places makes no difference.
fn pack_rest(
    loads: &[i64],
    lowest: usize,
    rooms: &mut [i64],
    packed: &mut Vec<usize>,
    steps: &mut usize,
) -> bool {
    let next = packed.len();
    let (Some(&load), Some(&smallest)) = (loads.get(next), loads.last()) else {
        return true;
    };
    let usable: i64 = rooms.iter().filter(|&&room| room >= smallest).sum();
    if *steps == 0 || usable < loads[next..].iter().sum() {
        return false;
    }
    *steps -= 1;
    // A load that fills a room exactly can't be placed any better.
    let exact = rooms.iter().position(|&room| room == load);
    let mut choices: Vec<_> = match exact {
        Some(run) => vec![run],
        None => (lowest..rooms.len())
            .filter(|&run| rooms[run] >= load)
            .collect(),
    };
    choices.sort_by_key(|&run| rooms[run]);
    choices.dedup_by_key(|run| rooms[*run]);
    for run in choices {
        rooms[run] -= load;
        packed.push(run);
        let equal = exact.is_none() && loads.get(next + 1) == Some(&load);
        if pack_rest(loads, if equal { run } else { 0 }, rooms, packed, steps) {
            return true;
        }
        packed.pop();
        rooms[run] += load;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{Freight, Planner, RunScore, Runs, Shipment, pack_rest, split, sum};
    use crate::routing::{self, Cargo, Network, Objective, Random, TravelEdge};

    struct Freighter {
        network: Network,
        end: Option<usize>,
        objectives: Vec<Objective>,
        changes: Vec<i64>,
        missions: Vec<Shipment>,
        capacity: u32,
    }

    impl Freighter {
        /// An empty ship at node 0 of a random map.
        fn new(random: &mut Random, capacity: u32) -> Self {
            let nodes = 20;
            let mut graph = Vec::new();
            for from in 1..nodes {
                let to = random.below(from);
                let cost = 1 + random.below(50) as u32;
                let is_jump = random.below(8) == 0;
                graph.extend([(from, to), (to, from)].map(|(from, to)| TravelEdge {
                    from,
                    to,
                    cost,
                    is_jump,
                }));
            }
            Self {
                network: Network::new(nodes, &graph).unwrap(),
                end: (random.below(2) == 0).then(|| random.below(nodes)),
                objectives: Vec::new(),
                changes: Vec::new(),
                missions: Vec::new(),
                capacity,
            }
        }

        /// Adds a mission with a load per pickup, dropped in equal parts.
        fn mission(&mut self, random: &mut Random, aboard: u32, pickups: &[u32], drops: usize) {
            let first = self.objectives.len();
            let total = i64::from(aboard + pickups.iter().sum::<u32>());
            let changes = pickups.iter().map(|&load| i64::from(load));
            self.changes.extend(changes);
            for drop in 0..drops as i64 {
                let drops = drops as i64;
                self.changes
                    .push(total * drop / drops - total * (drop + 1) / drops);
            }
            for i in 0..pickups.len() + drops {
                self.objectives.push(Objective {
                    node: random.below(20),
                    requires: if i < pickups.len() {
                        vec![]
                    } else {
                        (first..first + pickups.len()).collect()
                    },
                });
            }
            self.missions.push(Shipment {
                objectives: (first..self.objectives.len()).collect(),
                aboard,
            });
        }

        fn random_mission(&mut self, random: &mut Random, may_be_aboard: bool) {
            let size = 1 + random.below(self.capacity as usize * 2 / 3) as u32;
            if may_be_aboard && random.below(5) == 0 {
                self.mission(random, size / 2, &[], 1);
            } else {
                match random.below(6) {
                    0 => self.mission(random, 0, &[size / 2, size / 3], 1),
                    1 => self.mission(random, 0, &[0], 1),
                    2 => self.mission(random, 0, &[size], 2),
                    _ => self.mission(random, 0, &[size], 1),
                }
            }
        }

        fn freight(&self) -> Freight<'_> {
            Freight {
                objectives: &self.objectives,
                changes: &self.changes,
                missions: &self.missions,
                capacity: self.capacity,
            }
        }

        fn split(&self) -> Runs {
            split(&self.network, 0, self.end, &self.freight()).unwrap()
        }

        fn load(&self, run: &[usize]) -> i64 {
            let load = |&mission: &usize| self.freight().load(&self.missions[mission]);
            run.iter().map(load).sum()
        }

        /// Checks what every split must satisfy, and returns how it scores when
        /// each run is planned by itself.
        fn checked_score(&self, runs: &[Vec<usize>]) -> RunScore {
            let mut all: Vec<_> = runs.concat();
            all.sort_unstable();
            assert!(all.iter().copied().eq(0..self.missions.len()));
            let aboard: Vec<_> = (0..self.missions.len())
                .filter(|&i| self.missions[i].aboard > 0)
                .collect();
            for (i, run) in runs.iter().enumerate() {
                assert!(!run.is_empty() && run.is_sorted());
                let most = i64::from(self.capacity);
                let most = if i == 0 {
                    most.max(self.load(&aboard))
                } else {
                    most
                };
                assert!(self.load(run) <= most);
                assert!(i == 0 || run.iter().all(|i| !aboard.contains(i)));
            }
            self.score(runs)
        }

        fn score(&self, runs: &[Vec<usize>]) -> RunScore {
            let mut from = 0;
            let mut total = (0, 0, 0);
            for (i, run) in runs.iter().enumerate() {
                let mut objectives = Vec::new();
                let mut changes = Vec::new();
                let mut aboard = 0;
                for &mission in run {
                    let mission = &self.missions[mission];
                    aboard += i64::from(mission.aboard);
                    let shift = objectives.len();
                    for &stop in &mission.objectives {
                        let requires = &self.objectives[stop].requires;
                        let requires = requires.iter();
                        objectives.push(Objective {
                            node: self.objectives[stop].node,
                            requires: requires
                                .map(|prior| prior - mission.objectives[0] + shift)
                                .collect(),
                        });
                        changes.push(self.changes[stop]);
                    }
                }
                let cargo = Cargo {
                    capacity: self.capacity,
                    aboard,
                    changes,
                };
                let end = self.end.filter(|_| i + 1 == runs.len());
                let (route, fit) =
                    routing::plan_with_cargo(&self.network, from, &objectives, end, &cargo)
                        .unwrap();
                assert!(fit.fits || (i == 0 && aboard > 0));
                let mut visits = 0;
                let last = route.end_leg.iter().map(|leg| &leg.path);
                for path in route.legs.iter().map(|leg| &leg.path).chain(last) {
                    visits += usize::from(path.len() > 1);
                    from = *path.last().unwrap();
                }
                let score = (u64::from(route.total_cost), route.total_jumps, visits);
                total = sum(total, score);
            }
            total
        }

        /// The least number of runs and best score, by trying every split.
        fn brute_force(&self, runs: &mut Vec<Vec<usize>>, best: &mut Option<(usize, RunScore)>) {
            let placed: usize = runs.iter().map(Vec::len).sum();
            if placed == self.missions.len() {
                let aboard = |run: &Vec<usize>| run.iter().any(|&i| self.missions[i].aboard > 0);
                if !runs[1..].iter().any(aboard) {
                    let found = (runs.len(), self.checked_score(runs));
                    *best = Some(best.map_or(found, |best| best.min(found)));
                }
                return;
            }
            for run in 0..runs.len() {
                runs[run].push(placed);
                if self.load(&runs[run]) <= i64::from(self.capacity) {
                    self.brute_force(runs, best);
                }
                runs[run].pop();
            }
            for run in 0..=runs.len() {
                runs.insert(run, vec![placed]);
                self.brute_force(runs, best);
                runs.remove(run);
            }
        }

        fn planner<'a>(&'a self, freight: &'a Freight<'a>) -> Planner<'a> {
            Planner {
                network: &self.network,
                start: 0,
                end: self.end,
                freight,
                loads: self.missions.iter().map(|m| freight.load(m)).collect(),
                missions: (0..self.missions.len()).collect(),
                planned: Default::default(),
            }
        }
    }

    #[test]
    fn small_splits_match_brute_force() {
        let mut random = Random::new();
        let mut split = 0;
        for round in 0..60 {
            let mut ship = Freighter::new(&mut random, 24);
            for _ in 0..2 + round % 4 {
                ship.random_mission(&mut random, true);
            }
            let aboard: Vec<_> = (0..ship.missions.len())
                .filter(|&i| ship.missions[i].aboard > 0)
                .collect();
            if ship.load(&aboard) > 24 {
                continue;
            }
            let mut best = None;
            ship.brute_force(&mut vec![], &mut best);
            let runs = ship.split();
            assert!(runs.too_large.is_empty());
            let runs = runs.runs;
            assert_eq!(Some((runs.len(), ship.checked_score(&runs))), best);
            split += usize::from(runs.len() > 1);
        }
        assert!(split >= 20, "only {split} needed more than one run");
    }

    #[test]
    fn large_search_is_close_to_the_best_split() {
        let mut random = Random::new();
        let (mut total, mut best_total) = (0, 0);
        for _ in 0..30 {
            let mut ship = Freighter::new(&mut random, 24);
            while ship.objectives.len() < 11 {
                ship.random_mission(&mut random, true);
            }
            if ship.load(&(0..ship.missions.len()).collect::<Vec<_>>()) <= 24 {
                continue;
            }
            let freight = ship.freight();
            let exact = ship.planner(&freight).exact_split().unwrap();
            let large = ship.planner(&freight).large_split().unwrap();
            assert_eq!(exact.len(), large.len());
            let (exact, large) = (ship.checked_score(&exact), ship.checked_score(&large));
            assert!(large >= exact);
            total += large.0;
            best_total += exact.0;
        }
        assert!(total * 100 <= best_total * 103, "{total} for {best_total}");
    }

    #[test]
    fn large_splits_are_valid_and_repeatable() {
        let mut random = Random::new();
        for stops in [17, 60, 128] {
            let mut ship = Freighter::new(&mut random, 96);
            while ship.objectives.len() + 3 <= stops {
                ship.random_mission(&mut random, stops == 60);
            }
            let runs = ship.split();
            ship.checked_score(&runs.runs);
            let load = ship.load(&runs.runs.concat());
            assert!(runs.runs.len() as i64 >= load.div_euclid(96));
            assert_eq!(runs, ship.split());
        }
    }

    #[test]
    fn missions_that_are_too_large_or_done_are_left_out() {
        let mut random = Random::new();
        let mut ship = Freighter::new(&mut random, 10);
        ship.mission(&mut random, 0, &[6], 1);
        ship.mission(&mut random, 0, &[6, 5], 1);
        ship.mission(&mut random, 0, &[], 0);
        ship.mission(&mut random, 4, &[], 1);
        ship.mission(&mut random, 0, &[10], 2);
        let Runs { runs, too_large } = ship.split();
        assert_eq!(too_large, [1]);
        assert_eq!(runs, [vec![0, 3], vec![4]]);

        ship.capacity = 3;
        let Runs { runs, too_large } = ship.split();
        assert_eq!(too_large, [0, 1, 3, 4]);
        assert!(runs.is_empty());
    }

    #[test]
    fn cargo_aboard_is_in_the_first_run_even_if_it_needs_too_much_space() {
        let mut random = Random::new();
        for extra in [2, 12] {
            let mut ship = Freighter::new(&mut random, 10);
            ship.mission(&mut random, 0, &[1], 1);
            ship.mission(&mut random, 5, &[], 1);
            // Fits only after the one before is delivered.
            ship.mission(&mut random, 5, &[5], 1);
            ship.mission(&mut random, 0, &[0], 1);
            for _ in 0..extra {
                ship.mission(&mut random, 0, &[5], 1);
            }
            let runs = ship.split().runs;
            assert_eq!(runs.len(), 2 + extra / 2);
            assert!(runs[0].contains(&1) && runs[0].contains(&2));
            assert!(runs[0].iter().all(|mission| (1..=3).contains(mission)));
            ship.checked_score(&runs);
        }
    }

    #[test]
    fn packing_finds_a_perfect_fit_that_largest_first_misses() {
        // Tightest-first needs a third run here.
        let loads = [6, 5, 5, 4, 4, 4, 4, 4, 4];
        let mut rooms = [20, 20];
        let mut packed = Vec::new();
        assert!(pack_rest(&loads, 0, &mut rooms, &mut packed, &mut 10_000));
        assert_eq!(rooms, [0, 0]);
        assert!(!pack_rest(
            &loads,
            0,
            &mut [20, 19],
            &mut Vec::new(),
            &mut 10_000
        ));
    }
}
