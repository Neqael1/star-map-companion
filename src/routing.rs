use serde::Serialize;

/// Maximum number of pending pickup and delivery actions in a plan.
pub const MAX_OBJECTIVES: usize = u128::BITS as usize;
/// Only small plans use the exponential subset dynamic program.
pub const EXACT_OBJECTIVES: usize = 16;

/// Rounds of ruin and recreate that [`large_order`] spends on every plan.
const SEARCH_ROUNDS: usize = 5_000;
/// Most actions taken out of the order in one of those rounds.
const MAX_REMOVED: usize = 32;

/// Greedy orders that [`large_order_within`] tries, one per nearby first action.
const LOADED_STARTS: usize = 12;

pub const NO_ROUTE: &str = "no route satisfies the dependencies and graph connectivity";

/// Best (jumps, cost) for every pair of nodes, or `None` if unreachable.
pub type Distances = [Vec<Option<(usize, u32)>>];

/// A directed travel option between two map nodes. Jump edges count as a
/// system crossing; ordinary edges represent travel within a system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TravelEdge {
    pub from: usize,
    pub to: usize,
    pub cost: u32,
    pub is_jump: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Objective {
    pub node: usize,
    /// Indices of every pending objective that must be completed first.
    pub requires: Vec<usize>,
}

/// What the objectives do to the hold of the ship flying them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cargo {
    /// Most SCU the ship can carry.
    pub capacity: u32,
    /// SCU on the ship before the first objective.
    pub aboard: i64,
    /// SCU each objective adds to the hold, negative where it unloads. The load
    /// after a set of objectives does not depend on their order.
    pub changes: Vec<i64>,
}

impl Cargo {
    /// The most SCU aboard at any moment of an order.
    fn peak(&self, order: &[usize]) -> i64 {
        let mut load = self.aboard;
        order.iter().fold(load, |peak, &objective| {
            load += self.changes[objective];
            peak.max(load)
        })
    }

    fn holds(&self, load: i64) -> bool {
        load <= i64::from(self.capacity)
    }
}

/// How well a planned route suits the hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CargoFit {
    /// Most SCU aboard at any moment of the route.
    pub peak: u32,
    pub fits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Route {
    pub total_cost: u32,
    /// Number of system crossings in the planned route.
    pub total_jumps: usize,
    pub legs: Vec<RouteLeg>,
    /// Optional final leg to a requested end location after all objectives.
    pub end_leg: Option<EndLeg>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RouteLeg {
    /// Index into the objectives passed to [`plan_to`].
    pub objective: usize,
    pub cost: u32,
    /// Inclusive sequence of graph nodes, including both endpoints.
    pub path: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EndLeg {
    pub cost: u32,
    pub path: Vec<usize>,
}

/// The best path between every pair of nodes. Building one is far more
/// expensive than planning with it, so keep it for as long as the map is valid.
///
/// Each path first minimizes jump edges (system crossings), then minimizes its
/// weighted travel cost.
#[derive(Debug)]
pub struct Network {
    distance: Vec<Vec<Option<(usize, u32)>>>,
    /// First step of the best path from one node to another.
    next: Vec<Vec<Option<usize>>>,
}

impl Network {
    pub fn new(node_count: usize, edges: &[TravelEdge]) -> Result<Self, String> {
        for edge in edges {
            if edge.from >= node_count || edge.to >= node_count {
                return Err("edge endpoint is outside the graph".into());
            }
        }

        let mut distance = vec![vec![None::<(usize, u32)>; node_count]; node_count];
        let mut next = vec![vec![None; node_count]; node_count];
        for node in 0..node_count {
            distance[node][node] = Some((0, 0));
            next[node][node] = Some(node);
        }
        for edge in edges {
            let candidate = (usize::from(edge.is_jump), edge.cost);
            if distance[edge.from][edge.to].is_none_or(|old| candidate < old) {
                distance[edge.from][edge.to] = Some(candidate);
                next[edge.from][edge.to] = Some(edge.to);
            }
        }
        for middle in 0..node_count {
            for from in 0..node_count {
                let Some((first_jumps, first_cost)) = distance[from][middle] else {
                    continue;
                };
                for to in 0..node_count {
                    let Some((second_jumps, second_cost)) = distance[middle][to] else {
                        continue;
                    };
                    let Some(jumps) = first_jumps.checked_add(second_jumps) else {
                        continue;
                    };
                    let Some(cost) = first_cost.checked_add(second_cost) else {
                        continue;
                    };
                    let candidate = (jumps, cost);
                    if distance[from][to].is_none_or(|old| candidate < old) {
                        distance[from][to] = Some(candidate);
                        next[from][to] = next[from][middle];
                    }
                }
            }
        }
        Ok(Self { distance, next })
    }

    pub fn distances(&self) -> &Distances {
        &self.distance
    }
}

/// Plans all objectives in dependency order, then optionally travels to `end`.
/// Orders are optimal through [`EXACT_OBJECTIVES`], then use a bounded,
/// deterministic search that is usually close to optimal.
///
/// Cargo ordering minimizes total cost, including the final leg, then jump
/// count, then distinct visits. The returned paths include intermediate nodes.
pub fn plan_to(
    network: &Network,
    start: usize,
    objectives: &[Objective],
    end: Option<usize>,
) -> Result<Route, String> {
    check_request(network, start, objectives, end)?;
    let order = best_order(network, start, objectives, end)?;
    build_route(network, start, objectives, end, order)
}

/// Like [`plan_to`], but picks the best order that never puts more aboard than
/// the ship can carry. At each stop, cargo is unloaded before more is loaded.
///
/// If no such order is found, the route is planned without the limit and
/// `fits` is false. That is proof that none exists for up to
/// [`EXACT_OBJECTIVES`] objectives, and for hauling missions of any number,
/// where each drop waits for all pickups of its own mission and nothing else.
/// For other dependencies in larger plans, an order may have been missed.
pub fn plan_with_cargo(
    network: &Network,
    start: usize,
    objectives: &[Objective],
    end: Option<usize>,
    cargo: &Cargo,
) -> Result<(Route, CargoFit), String> {
    check_request(network, start, objectives, end)?;
    if cargo.changes.len() != objectives.len() {
        return Err("every objective needs a cargo change".into());
    }
    // An unlimited order that happens to fit is also the best one that fits.
    let free = best_order(network, start, objectives, end)?;
    let mut order = unload_first(&free, objectives, cargo);
    if !cargo.holds(cargo.peak(&order)) && cargo.holds(cargo.aboard) {
        let distance = &network.distance;
        let limited = if objectives.len() <= EXACT_OBJECTIVES {
            exact_order(start, objectives, distance, end, Some(cargo))
        } else {
            large_order_within(start, objectives, distance, end, cargo, &free)
        };
        if let Some(limited) = limited {
            order = unload_first(&limited, objectives, cargo);
        }
    }
    let peak = cargo.peak(&order);
    let fit = CargoFit {
        peak: u32::try_from(peak.max(0)).unwrap_or(u32::MAX),
        fits: cargo.holds(peak),
    };
    let route = build_route(network, start, objectives, end, order)?;
    Ok((route, fit))
}

/// Unloads before loading at each stop, except cargo that is only collected
/// there. The stops and their order stay the same, and the load never grows.
fn unload_first(order: &[usize], objectives: &[Objective], cargo: &Cargo) -> Vec<usize> {
    order
        .chunk_by(|&a, &b| objectives[a].node == objectives[b].node)
        .flat_map(|visit| {
            let (unload, rest): (Vec<_>, Vec<_>) = visit.iter().partition(|&&objective| {
                cargo.changes[objective] < 0
                    && !objectives[objective]
                        .requires
                        .iter()
                        .any(|required| visit.contains(required))
            });
            unload.into_iter().chain(rest)
        })
        .collect()
}

fn check_request(
    network: &Network,
    start: usize,
    objectives: &[Objective],
    end: Option<usize>,
) -> Result<(), String> {
    let node_count = network.distance.len();
    if start >= node_count {
        return Err("start node is outside the graph".into());
    }
    if objectives.len() > MAX_OBJECTIVES {
        return Err(format!("at most {MAX_OBJECTIVES} objectives are supported"));
    }
    if end.is_some_and(|node| node >= node_count) {
        return Err("end node is outside the graph".into());
    }
    for (index, objective) in objectives.iter().enumerate() {
        if objective.node >= node_count {
            return Err(format!("objective {index} node is outside the graph"));
        }
        for &required in &objective.requires {
            if required >= objectives.len() || required == index {
                return Err(format!("objective {index} has an invalid dependency"));
            }
        }
    }
    Ok(())
}

/// The order to plan when cargo space does not matter.
fn best_order(
    network: &Network,
    start: usize,
    objectives: &[Objective],
    end: Option<usize>,
) -> Result<Vec<usize>, String> {
    let distance = &network.distance;
    let count = objectives.len();
    if count == 0 {
        Some(Vec::new())
    } else if count <= EXACT_OBJECTIVES {
        exact_order(start, objectives, distance, end, None)
    } else {
        large_order(start, objectives, distance, end)
    }
    .ok_or_else(|| {
        if end.is_some() {
            "no route satisfies the dependencies, graph connectivity, and desired end location"
                .to_string()
        } else {
            NO_ROUTE.to_string()
        }
    })
}

fn build_route(
    network: &Network,
    start: usize,
    objectives: &[Objective],
    end: Option<usize>,
    order: Vec<usize>,
) -> Result<Route, String> {
    let Network { distance, next } = network;
    let mut legs = Vec::with_capacity(order.len());
    let mut total_cost = 0u32;
    let mut total_jumps = 0usize;
    let mut from = start;
    for objective in order {
        let to = objectives[objective].node;
        let (jumps, cost) =
            distance[from][to].ok_or_else(|| "route reconstruction failed".to_string())?;
        total_cost = total_cost.checked_add(cost).ok_or("route cost overflow")?;
        total_jumps = total_jumps
            .checked_add(jumps)
            .ok_or("route jump count overflow")?;
        let path = reconstruct_path(next, from, to)?;
        from = to;
        legs.push(RouteLeg {
            objective,
            cost,
            path,
        });
    }
    let end_leg = if let Some(to) = end {
        let (jumps, cost) = distance[from][to]
            .ok_or_else(|| "end location is unreachable after the cargo objectives".to_string())?;
        total_cost = total_cost.checked_add(cost).ok_or("route cost overflow")?;
        total_jumps = total_jumps
            .checked_add(jumps)
            .ok_or("route jump count overflow")?;
        Some(EndLeg {
            cost,
            path: reconstruct_path(next, from, to)?,
        })
    } else {
        None
    };
    Ok(Route {
        total_cost,
        total_jumps,
        legs,
        end_leg,
    })
}

#[cfg(test)]
pub fn plan(
    node_count: usize,
    edges: &[TravelEdge],
    start: usize,
    objectives: &[Objective],
) -> Result<Route, String> {
    plan_to(&Network::new(node_count, edges)?, start, objectives, None)
}

fn reconstruct_path(
    next: &[Vec<Option<usize>>],
    mut from: usize,
    to: usize,
) -> Result<Vec<usize>, String> {
    let mut path = vec![from];
    while from != to {
        from = next[from][to].ok_or("route reconstruction failed")?;
        path.push(from);
        if path.len() > next.len() {
            return Err("route reconstruction encountered a path cycle".into());
        }
    }
    Ok(path)
}

fn exact_order(
    start: usize,
    objectives: &[Objective],
    distance: &Distances,
    end: Option<usize>,
    cargo: Option<&Cargo>,
) -> Option<Vec<usize>> {
    let orders = ExactOrders::new(start, objectives, distance, cargo);
    let full = (1 << objectives.len()) - 1;
    let (last, _) = orders.finish(full, objectives, distance, end)?;
    Some(orders.order(full, last))
}

/// The best way to complete each set of objectives, for each possible last one.
/// A set is a bit mask, and only sets with all dependencies inside are reached.
pub struct ExactOrders {
    scores: Vec<Vec<Option<ExactScore>>>,
    previous: Vec<Vec<Option<usize>>>,
}

/// Cost, jumps and distinct visits, in order of importance.
type ExactScore = (u32, usize, usize);

impl ExactOrders {
    /// With `cargo`, sets that overfill the ship are left out. What is aboard
    /// depends only on the set, so the result stays exact.
    pub fn new(
        start: usize,
        objectives: &[Objective],
        distance: &Distances,
        cargo: Option<&Cargo>,
    ) -> Self {
        let count = objectives.len();
        let state_count = 1usize << count;
        let fits: Vec<bool> = cargo.map_or_else(Vec::new, |cargo| {
            let mut loads = vec![cargo.aboard; state_count];
            for mask in 1..state_count {
                let newest = mask.trailing_zeros() as usize;
                loads[mask] = loads[mask & (mask - 1)] + cargo.changes[newest];
            }
            loads.into_iter().map(|load| cargo.holds(load)).collect()
        });
        let allowed = |mask: usize| fits.is_empty() || fits[mask];
        // Cost remains the primary cargo-ordering objective. Resolve cost ties by
        // jump count, then group actions at the same physical stop where possible.
        let mut scores = vec![vec![None::<ExactScore>; count]; state_count];
        let mut previous = vec![vec![None::<usize>; count]; state_count];
        for objective in 0..count {
            if objectives[objective].requires.is_empty()
                && allowed(1 << objective)
                && let Some((jumps, cost)) = distance[start][objectives[objective].node]
            {
                let visits = usize::from(start != objectives[objective].node);
                scores[1 << objective][objective] = Some((cost, jumps, visits));
            }
        }

        for mask in 1..state_count {
            for last in 0..count {
                let Some((current_cost, current_jumps, current_visits)) = scores[mask][last] else {
                    continue;
                };
                for candidate in 0..count {
                    let bit = 1 << candidate;
                    if mask & bit != 0
                        || objectives[candidate]
                            .requires
                            .iter()
                            .any(|required| mask & (1 << required) == 0)
                        || !allowed(mask | bit)
                    {
                        continue;
                    }
                    let Some((leg_jumps, leg_cost)) =
                        distance[objectives[last].node][objectives[candidate].node]
                    else {
                        continue;
                    };
                    let Some(total) = current_cost.checked_add(leg_cost) else {
                        continue;
                    };
                    let Some(jumps) = current_jumps.checked_add(leg_jumps) else {
                        continue;
                    };
                    let visits = current_visits
                        + usize::from(objectives[last].node != objectives[candidate].node);
                    let next_mask = mask | bit;
                    if scores[next_mask][candidate].is_none_or(|old| (total, jumps, visits) < old) {
                        scores[next_mask][candidate] = Some((total, jumps, visits));
                        previous[next_mask][candidate] = Some(last);
                    }
                }
            }
        }

        Self { scores, previous }
    }

    /// The best last objective of a set and its (cost, jumps, visits), counting
    /// the final leg to `end`.
    pub fn finish(
        &self,
        mask: usize,
        objectives: &[Objective],
        distance: &Distances,
        end: Option<usize>,
    ) -> Option<(usize, (u64, usize, usize))> {
        (0..objectives.len())
            .filter_map(|last| {
                let (cost, jumps, visits) = self.scores[mask][last]?;
                let from = objectives[last].node;
                let to = end.unwrap_or(from);
                let (extra_jumps, extra_cost) = distance[from][to]?;
                let score = (
                    u64::from(cost) + u64::from(extra_cost),
                    jumps + extra_jumps,
                    visits + usize::from(from != to),
                );
                Some((last, score))
            })
            .min_by_key(|&(last, score)| (score, last))
    }

    fn order(&self, mut mask: usize, mut last: usize) -> Vec<usize> {
        let mut order = Vec::new();
        loop {
            order.push(last);
            let bit = 1 << last;
            let prior = self.previous[mask][last];
            mask ^= bit;
            let Some(prior) = prior else { break };
            last = prior;
        }
        order.reverse();
        order
    }
}

/// A route score that adds and compares like exact_order's (cost, jumps, visits)
/// tuple, packed into one integer. The fields cannot run into each other: 129
/// legs cost under 2^40, and jumps are bounded by the size of the graph.
pub type Score = i128;
/// Outweighs any possible route, while leaving room to add several.
const UNREACHABLE: Score = 1 << 110;

/// A search over orders of up to 128 actions. Orders are bracketed by the start
/// and end, which are numbered `count` and `count + 1`, so that every action
/// has a neighbor on both sides.
pub struct OrderSearch {
    count: usize,
    /// Every action that must be done earlier, directly or indirectly, one bit
    /// each. Any order that respects these is also reachable leg by leg.
    required: Vec<u128>,
    /// Score of the leg between each pair, indexed by [`OrderSearch::leg`].
    legs: Vec<Score>,
}

impl OrderSearch {
    /// Returns `None` if the dependencies are cyclic.
    pub fn new(
        start: usize,
        objectives: &[Objective],
        distance: &Distances,
        end: Option<usize>,
    ) -> Option<Self> {
        let count = objectives.len();
        let nodes: Vec<_> = objectives
            .iter()
            .map(|objective| Some(objective.node))
            .chain([Some(start), end])
            .collect();
        let mut legs = Vec::with_capacity(nodes.len() * nodes.len());
        for &from in &nodes {
            for &to in &nodes {
                legs.push(match (from, to) {
                    (Some(from), Some(to)) => match distance[from][to] {
                        Some((jumps, cost)) => {
                            (Score::from(cost) << 64)
                                + ((jumps as Score) << 16)
                                + Score::from(from != to)
                        }
                        None => UNREACHABLE,
                    },
                    // Without a requested end, finishing anywhere is free.
                    _ => 0,
                });
            }
        }

        // On directed maps, anything we cannot reach after visiting a node must
        // also be done first.
        let mut required = vec![0u128; count];
        for (i, objective) in objectives.iter().enumerate() {
            for &prior in &objective.requires {
                required[i] |= 1 << prior;
            }
            for (j, other) in objectives.iter().enumerate() {
                if distance[objective.node][other.node].is_none() {
                    required[i] |= 1 << j;
                }
            }
        }
        // Include indirect requirements, so that they still hold while the
        // actions linking them are out of the order.
        for middle in 0..count {
            for i in 0..count {
                if required[i] & (1 << middle) != 0 {
                    required[i] |= required[middle];
                }
            }
        }
        let cyclic = (0..count).any(|i| required[i] & (1 << i) != 0);
        (!cyclic).then_some(Self {
            count,
            required,
            legs,
        })
    }

    pub fn leg(&self, from: usize, to: usize) -> Score {
        self.legs[from * (self.count + 2) + to]
    }

    fn score(&self, order: &[usize]) -> Score {
        order.windows(2).map(|leg| self.leg(leg[0], leg[1])).sum()
    }

    /// Takes the cheapest ready action after each possible first one, and
    /// returns the best of those orders.
    fn greedy(&self) -> Option<Vec<usize>> {
        (0..self.count)
            .filter(|&first| self.required[first] == 0)
            .map(|first| {
                let mut order = vec![self.count, first];
                let mut done = 1u128 << first;
                let mut from = first;
                while let Some(ready) = (0..self.count)
                    .filter(|&i| done & (1 << i) == 0 && self.required[i] & !done == 0)
                    .min_by_key(|&i| self.leg(from, i))
                {
                    order.push(ready);
                    done |= 1 << ready;
                    from = ready;
                }
                order.push(self.count + 1);
                order
            })
            .min_by_key(|order| self.score(order))
    }

    /// Finds the cheapest valid position for an action missing from `order`,
    /// and the score it adds there. `present` has a bit for each action in
    /// `order`; those that are absent do not constrain the position.
    pub fn cheapest_position(&self, order: &[usize], present: u128, item: usize) -> (usize, Score) {
        let mut waiting = self.required[item] & present;
        let mut best = (0, Score::MAX);
        for (i, leg) in order.windows(2).enumerate() {
            let (from, to) = (leg[0], leg[1]);
            if waiting == 0 {
                let added = self.leg(from, item) + self.leg(item, to) - self.leg(from, to);
                if added < best.1 {
                    best = (i + 1, added);
                }
            }
            // Stop at the end, or at the first action that depends on this one.
            if to > self.count || self.required[to] & (1 << item) != 0 {
                break;
            }
            waiting &= !(1 << to);
        }
        best
    }

    /// Moves each action to its cheapest position, if that is an improvement.
    fn relocate(&self, order: &mut Vec<usize>) {
        for item in 0..self.count {
            let Some(old) = order.iter().position(|&i| i == item) else {
                continue;
            };
            let before = self.score(order);
            order.remove(old);
            let removed = before - self.score(order);
            let (new, added) = self.cheapest_position(order, u128::MAX, item);
            order.insert(if added < removed { new } else { old }, item);
        }
    }

    /// Repeatedly takes some actions out and puts each back where it is
    /// cheapest. Slightly worse orders are accepted early on to escape local
    /// optima, but the result is never worse than the given order. With a
    /// `hold`, the given order must fit it, and so does the result.
    fn ruin_and_recreate(&self, order: Vec<usize>, hold: Option<&Hold>) -> Vec<usize> {
        let mut random = Random::new();
        let mut current_score = self.score(&order);
        let mut current = order.clone();
        let mut best_score = current_score;
        let mut best = order;
        let mut trial = Vec::with_capacity(current.len());
        let mut removed = Vec::with_capacity(MAX_REMOVED);
        // Tolerate orders 10% worse than the best at first, falling to none.
        let tolerance_step = best_score / 10 / SEARCH_ROUNDS as Score;

        for round in 0..SEARCH_ROUNDS {
            trial.clone_from(&current);
            removed.clear();
            let size = 1 + random.below(self.count.min(MAX_REMOVED));
            if random.below(2) == 0 {
                let first = 1 + random.below(self.count + 1 - size);
                removed.extend(trial.drain(first..first + size));
            } else {
                for left in (self.count + 1 - size..=self.count).rev() {
                    removed.push(trial.remove(1 + random.below(left)));
                }
            }

            let mut present = u128::MAX;
            for &item in &removed {
                present &= !(1 << item);
            }
            if let Some(hold) = hold
                && !self.refill(hold, &mut trial, present, &mut removed, &mut random)
            {
                continue;
            }
            while !removed.is_empty() {
                let item = removed.swap_remove(random.below(removed.len()));
                let (position, _) = self.cheapest_position(&trial, present, item);
                trial.insert(position, item);
                present |= 1 << item;
            }

            let score = self.score(&trial);
            let tolerance = tolerance_step * (SEARCH_ROUNDS - round) as Score;
            if score <= current_score || score < best_score + tolerance {
                std::mem::swap(&mut current, &mut trial);
                current_score = score;
                if score < best_score {
                    best_score = score;
                    best.clone_from(&current);
                }
            }
        }
        best
    }
}

/// Limits an [`OrderSearch`] to orders that never overfill the ship.
struct Hold {
    capacity: i64,
    /// Change in load at each place in a bracketed order: the actions, then the
    /// start, which brings what is already aboard, and the end.
    changes: Vec<i64>,
    /// Actions tied together by dependencies, such as one mission, each group
    /// in an order that loads as late as possible.
    groups: Vec<Vec<usize>>,
    group_of: Vec<usize>,
}

impl Hold {
    fn new(search: &OrderSearch, cargo: &Cargo) -> Self {
        let mut changes = cargo.changes.clone();
        changes.extend([cargo.aboard, 0]);

        let mut group_of: Vec<_> = (0..search.count).collect();
        for item in 0..search.count {
            for other in 0..search.count {
                let (from, to) = (group_of[other], group_of[item]);
                if search.required[item] & (1 << other) != 0 && from != to {
                    for group in &mut group_of {
                        if *group == from {
                            *group = to;
                        }
                    }
                }
            }
        }
        let mut groups = vec![Vec::new(); search.count];
        let mut done = 0u128;
        // Requirements are never cyclic, so an action is ready every time.
        while let Some(ready) = (0..search.count)
            .filter(|&i| done & (1 << i) == 0 && search.required[i] & !done == 0)
            .min_by_key(|&i| changes[i] >= 0)
        {
            groups[group_of[ready]].push(ready);
            done |= 1 << ready;
        }
        Self {
            capacity: i64::from(cargo.capacity),
            changes,
            groups,
            group_of,
        }
    }

    fn peak(&self, order: &[usize]) -> i64 {
        let mut load = 0;
        let loads = order.iter().map(|&item| {
            load += self.changes[item];
            load
        });
        loads.max().unwrap_or(0)
    }

    /// Whether everything not yet `done` can still be completed with `load`
    /// aboard, by finishing one group after another.
    ///
    /// For hauling missions the answer is exact. Collecting part of a mission
    /// early only fills the ship, so doing each one in a single go is no worse.
    /// Then those that leave the ship no fuller go first, the smallest needed
    /// space first, and the others go in the mirrored order, as that is what
    /// they are when time runs backwards.
    fn can_finish(&self, done: u128, load: i64) -> bool {
        let mut steps: Vec<_> = self
            .groups
            .iter()
            .filter_map(|group| {
                let (mut net, mut peak) = (0, 0);
                for &item in group {
                    if done & (1 << item) == 0 {
                        net += self.changes[item];
                        peak = peak.max(net);
                    }
                }
                // Nothing left to do, or nothing that could overfill the ship.
                (net != 0 || peak != 0).then_some((net, peak))
            })
            .collect();
        steps.sort_unstable_by_key(|&(net, peak)| {
            (net > 0, if net > 0 { net - peak } else { peak })
        });
        let mut load = load;
        steps.into_iter().all(|(net, peak)| {
            let fits = load + peak <= self.capacity;
            load += net;
            fits
        })
    }
}

impl OrderSearch {
    /// Repeatedly takes the ready action with the lowest `rank`, given the one
    /// before it, that leaves a way to finish without overfilling the ship.
    fn loaded_order(
        &self,
        hold: &Hold,
        first: Option<usize>,
        rank: impl Fn(usize, usize) -> Score,
    ) -> Option<Vec<usize>> {
        let mut order = vec![self.count];
        let mut done = 0u128;
        let mut load = hold.changes[self.count];
        while order.len() <= self.count {
            let from = order[order.len() - 1];
            let mut ready: Vec<_> = (0..self.count)
                .filter(|&i| done & (1 << i) == 0 && self.required[i] & !done == 0)
                .filter(|&i| order.len() > 1 || first.is_none_or(|first| first == i))
                .map(|i| (rank(from, i), i))
                .collect();
            ready.sort_unstable();
            let (_, next) = ready.into_iter().find(|&(_, i)| {
                let after = load + hold.changes[i];
                after <= hold.capacity
                    && (hold.changes[i] <= 0 || hold.can_finish(done | 1 << i, after))
            })?;
            order.push(next);
            done |= 1 << next;
            load += hold.changes[next];
        }
        order.push(self.count + 1);
        Some(order)
    }

    /// Like [`OrderSearch::cheapest_position`], but among the positions that
    /// overfill the ship least, which normally is not at all.
    fn cheapest_fit(
        &self,
        hold: &Hold,
        order: &[usize],
        present: u128,
        item: usize,
    ) -> (usize, Score) {
        // Highest load from each place in the order onwards.
        let mut later: [i64; MAX_OBJECTIVES + 2] = [0; MAX_OBJECTIVES + 2];
        let mut load: i64 = order.iter().map(|&i| hold.changes[i]).sum();
        let mut highest = i64::MIN;
        for (i, &done) in order.iter().enumerate().rev() {
            highest = highest.max(load);
            later[i] = highest;
            load -= hold.changes[done];
        }

        let change = hold.changes[item];
        let mut earlier = i64::MIN;
        let mut waiting = self.required[item] & present;
        let mut best = (0, Score::MAX);
        let mut least_excess = i64::MAX;
        for (i, leg) in order.windows(2).enumerate() {
            let (from, to) = (leg[0], leg[1]);
            load += hold.changes[from];
            earlier = earlier.max(load);
            if waiting == 0 {
                let peak = earlier.max(load + change).max(later[i + 1] + change);
                let excess = (peak - hold.capacity).max(0);
                let added = self.leg(from, item) + self.leg(item, to) - self.leg(from, to);
                if (excess, added) < (least_excess, best.1) {
                    least_excess = excess;
                    best = (i + 1, added);
                }
            }
            if to > self.count || self.required[to] & (1 << item) != 0 {
                break;
            }
            waiting &= !(1 << to);
        }
        best
    }

    /// Puts all `removed` actions back in `order` and tells if it fits.
    ///
    /// The load of an unfinished order is only right if every collected load
    /// has its drops, so drops go in first: those of cargo still being
    /// collected in `order`, then one group at a time with its drops before
    /// its pickups.
    fn refill(
        &self,
        hold: &Hold,
        order: &mut Vec<usize>,
        mut present: u128,
        removed: &mut Vec<usize>,
        random: &mut Random,
    ) -> bool {
        for i in (1..removed.len()).rev() {
            removed.swap(i, random.below(i + 1));
        }
        let mut turn = [usize::MAX; MAX_OBJECTIVES];
        for (i, &item) in removed.iter().enumerate() {
            let group = &mut turn[hold.group_of[item]];
            *group = i.min(*group);
        }
        removed.sort_by_key(|&item| {
            let drop = hold.changes[item] < 0;
            let collected = drop && self.required[item] & !present == 0;
            (
                !collected,
                if collected {
                    0
                } else {
                    turn[hold.group_of[item]]
                },
                !drop,
            )
        });
        for item in removed.drain(..) {
            let (position, _) = self.cheapest_fit(hold, order, present, item);
            order.insert(position, item);
            present |= 1 << item;
        }
        hold.peak(order) <= hold.capacity
    }

    /// Like [`OrderSearch::relocate`], for an order that fits and stays so.
    fn relocate_within(&self, hold: &Hold, order: &mut Vec<usize>) {
        for item in 0..self.count {
            let Some(old) = order.iter().position(|&i| i == item) else {
                continue;
            };
            let before = self.score(order);
            order.remove(old);
            let removed = before - self.score(order);
            let (new, added) = self.cheapest_fit(hold, order, u128::MAX, item);
            order.insert(if added < removed { new } else { old }, item);
        }
    }
}

/// Xorshift generator with a fixed seed, so that equal requests get equal plans.
pub struct Random(u64);

impl Random {
    pub fn new() -> Self {
        Self(0x9E37_79B9_7F4A_7C15)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

fn large_order(
    start: usize,
    objectives: &[Objective],
    distance: &Distances,
    end: Option<usize>,
) -> Option<Vec<usize>> {
    let search = OrderSearch::new(start, objectives, distance, end)?;
    let mut order = search.greedy()?;
    for _ in 0..2 {
        search.relocate(&mut order);
    }
    order = search.ruin_and_recreate(order, None);
    // Only the first and last legs can be unreachable here.
    let reachable = search.score(&order) < UNREACHABLE;
    reachable.then(|| order[1..=objectives.len()].to_vec())
}

/// Like [`large_order`], for orders that never overfill the ship. `free` is the
/// order to follow where cargo space allows.
fn large_order_within(
    start: usize,
    objectives: &[Objective],
    distance: &Distances,
    end: Option<usize>,
    cargo: &Cargo,
    free: &[usize],
) -> Option<Vec<usize>> {
    let search = OrderSearch::new(start, objectives, distance, end)?;
    let hold = Hold::new(&search, cargo);
    if !hold.can_finish(0, cargo.aboard) {
        return None;
    }
    let mut position = vec![0; search.count];
    for (i, &item) in free.iter().enumerate() {
        position[item] = i as Score;
    }
    let mut firsts: Vec<_> = (0..search.count)
        .filter(|&first| search.required[first] == 0)
        .collect();
    firsts.sort_by_key(|&first| search.leg(search.count, first));
    let nearest = firsts.into_iter().take(LOADED_STARTS);
    let mut order = std::iter::once(search.loaded_order(&hold, None, |_, item| position[item]))
        .chain(nearest.map(|first| {
            search.loaded_order(&hold, Some(first), |from, item| search.leg(from, item))
        }))
        .flatten()
        .min_by_key(|order| search.score(order))?;
    for _ in 0..2 {
        search.relocate_within(&hold, &mut order);
    }
    order = search.ruin_and_recreate(order, Some(&hold));
    let reachable = search.score(&order) < UNREACHABLE;
    reachable.then(|| order[1..=objectives.len()].to_vec())
}

#[cfg(test)]
mod tests {
    use super::{
        Cargo, EXACT_OBJECTIVES, Network, Objective, Random, Route, TravelEdge, exact_order,
        large_order, large_order_within, plan, plan_with_cargo,
    };

    fn plan_to(
        node_count: usize,
        edges: &[TravelEdge],
        start: usize,
        objectives: &[Objective],
        end: Option<usize>,
    ) -> Result<Route, String> {
        super::plan_to(&Network::new(node_count, edges)?, start, objectives, end)
    }

    #[test]
    fn fixed_end_station_changes_optimal_cargo_order_and_adds_final_leg() {
        let objectives = [
            Objective {
                node: 1,
                requires: vec![],
            },
            Objective {
                node: 2,
                requires: vec![],
            },
        ];
        let graph = edges(&[
            (0, 1, 1),
            (0, 2, 2),
            (1, 2, 1),
            (2, 1, 1),
            (1, 3, 1),
            (2, 3, 20),
        ]);
        let open = plan(4, &graph, 0, &objectives).unwrap();
        let fixed = plan_to(4, &graph, 0, &objectives, Some(3)).unwrap();
        assert_eq!(
            open.legs
                .iter()
                .map(|leg| leg.objective)
                .collect::<Vec<_>>(),
            [0, 1]
        );
        assert_eq!(
            fixed
                .legs
                .iter()
                .map(|leg| leg.objective)
                .collect::<Vec<_>>(),
            [1, 0]
        );
        assert_eq!(fixed.end_leg.as_ref().unwrap().path, [1, 3]);
        assert_eq!(fixed.total_cost, 4);
    }

    #[test]
    fn fixed_end_station_reports_unreachable_final_leg() {
        let objective = [Objective {
            node: 1,
            requires: vec![],
        }];
        assert!(
            plan_to(3, &edges(&[(0, 1, 1)]), 0, &objective, Some(2))
                .unwrap_err()
                .contains("desired end location")
        );
    }

    #[test]
    fn final_destination_without_cargo_keeps_navigation_and_arrival() {
        let graph = [
            TravelEdge {
                from: 0,
                to: 1,
                cost: 4,
                is_jump: false,
            },
            TravelEdge {
                from: 1,
                to: 2,
                cost: 3,
                is_jump: true,
            },
            TravelEdge {
                from: 2,
                to: 3,
                cost: 2,
                is_jump: false,
            },
        ];
        let crossing = plan_to(4, &graph, 0, &[], Some(3)).unwrap();
        assert_eq!(crossing.end_leg.unwrap().path, [0, 1, 2, 3]);
        assert_eq!((crossing.total_cost, crossing.total_jumps), (9, 1));
        let arrived = plan_to(4, &graph, 3, &[], Some(3)).unwrap();
        assert_eq!(arrived.end_leg.unwrap().path, [3]);
        assert_eq!(arrived.total_cost, 0);
    }

    fn edges(items: &[(usize, usize, u32)]) -> Vec<TravelEdge> {
        items
            .iter()
            .map(|&(from, to, cost)| TravelEdge {
                from,
                to,
                cost,
                is_jump: false,
            })
            .collect()
    }

    #[test]
    fn chooses_cheapest_precedence_valid_order_and_keeps_intermediate_nodes() {
        let objectives = [
            Objective {
                node: 2,
                requires: vec![1],
            },
            Objective {
                node: 1,
                requires: vec![],
            },
            Objective {
                node: 3,
                requires: vec![],
            },
        ];
        let route = plan(
            4,
            &edges(&[(0, 1, 4), (1, 2, 2), (0, 2, 20), (2, 3, 3), (1, 3, 10)]),
            0,
            &objectives,
        )
        .unwrap();

        assert_eq!(route.total_cost, 9);
        assert_eq!(
            route
                .legs
                .iter()
                .map(|leg| leg.objective)
                .collect::<Vec<_>>(),
            [1, 0, 2]
        );
        assert_eq!(route.legs[0].path, [0, 1]);
        assert_eq!(route.legs[1].path, [1, 2]);
    }

    #[test]
    fn co_located_objectives_have_single_node_legs() {
        let route = plan(
            1,
            &[],
            0,
            &[Objective {
                node: 0,
                requires: vec![],
            }],
        )
        .unwrap();
        assert_eq!(route.total_cost, 0);
        assert_eq!(route.legs[0].path, [0]);
    }

    #[test]
    fn avoids_system_detour_when_a_zero_jump_leg_exists() {
        let graph = [
            TravelEdge {
                from: 0,
                to: 1,
                cost: 80,
                is_jump: false,
            },
            TravelEdge {
                from: 0,
                to: 2,
                cost: 1,
                is_jump: true,
            },
            TravelEdge {
                from: 2,
                to: 3,
                cost: 1,
                is_jump: false,
            },
            TravelEdge {
                from: 3,
                to: 1,
                cost: 1,
                is_jump: true,
            },
        ];
        let route = plan(
            4,
            &graph,
            0,
            &[Objective {
                node: 1,
                requires: vec![],
            }],
        )
        .unwrap();
        assert_eq!(route.total_jumps, 0);
        assert_eq!(route.total_cost, 80);
        assert_eq!(route.legs[0].path, [0, 1]);
    }

    #[test]
    fn prefers_direct_gate_over_cheaper_path_through_a_third_system() {
        let graph = [
            TravelEdge {
                from: 0,
                to: 1,
                cost: 80,
                is_jump: true,
            },
            TravelEdge {
                from: 0,
                to: 2,
                cost: 1,
                is_jump: true,
            },
            TravelEdge {
                from: 2,
                to: 3,
                cost: 1,
                is_jump: false,
            },
            TravelEdge {
                from: 3,
                to: 1,
                cost: 1,
                is_jump: true,
            },
        ];
        let route = plan(
            4,
            &graph,
            0,
            &[Objective {
                node: 1,
                requires: vec![],
            }],
        )
        .unwrap();
        assert_eq!(route.total_jumps, 1);
        assert_eq!(route.total_cost, 80);
        assert_eq!(route.legs[0].path, [0, 1]);
    }

    #[test]
    fn groups_co_located_actions_on_equal_cost_routes() {
        let objectives = [
            Objective {
                node: 1,
                requires: vec![],
            },
            Objective {
                node: 2,
                requires: vec![],
            },
            Objective {
                node: 1,
                requires: vec![],
            },
            Objective {
                node: 1,
                requires: vec![],
            },
        ];
        let route = plan(
            3,
            &edges(&[(0, 1, 1), (0, 2, 1), (1, 2, 1), (2, 1, 1)]),
            0,
            &objectives,
        )
        .unwrap();

        assert_eq!(route.total_cost, 2);
        let visited_nodes: Vec<_> = route
            .legs
            .iter()
            .map(|leg| objectives[leg.objective].node)
            .collect();
        assert_eq!(visited_nodes[1], visited_nodes[2]);
        assert_eq!(visited_nodes[2], visited_nodes[3]);
    }

    #[test]
    fn groups_independent_same_place_actions_when_dependencies_allow() {
        let objectives = [
            Objective {
                node: 1,
                requires: vec![2],
            },
            Objective {
                node: 1,
                requires: vec![],
            },
            Objective {
                node: 2,
                requires: vec![],
            },
        ];
        let route = plan(
            3,
            &edges(&[(0, 1, 1), (0, 2, 1), (1, 2, 1), (2, 1, 1)]),
            0,
            &objectives,
        )
        .unwrap();

        assert_eq!(route.total_cost, 2);
        let visited_nodes: Vec<_> = route
            .legs
            .iter()
            .map(|leg| objectives[leg.objective].node)
            .collect();
        assert_eq!(visited_nodes, [2, 1, 1]);
        assert!(route.legs[0].objective == 2);
        assert!(route.legs[1..].iter().any(|leg| leg.objective == 0));
    }

    #[test]
    fn rejects_invalid_dependencies_and_unreachable_objectives() {
        assert!(
            plan(
                2,
                &[],
                0,
                &[Objective {
                    node: 1,
                    requires: vec![0]
                }]
            )
            .is_err()
        );
        assert!(
            plan(
                2,
                &[],
                0,
                &[Objective {
                    node: 1,
                    requires: vec![]
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn routes_128_actions_in_reverse_dependency_order() {
        let mut objectives: Vec<_> = (0..128)
            .map(|i| Objective {
                node: i % 2,
                requires: if i == 127 { vec![] } else { vec![i + 1] },
            })
            .collect();
        let graph = edges(&[(0, 1, 3), (1, 0, 1)]);
        let route = plan(2, &graph, 0, &objectives).unwrap();
        assert_eq!(route.total_cost, 64 * 4);
        assert!(
            route
                .legs
                .iter()
                .map(|leg| leg.objective)
                .eq((0..128).rev())
        );

        objectives.push(Objective {
            node: 0,
            requires: vec![],
        });
        assert_eq!(
            plan(2, &graph, 0, &objectives).unwrap_err(),
            "at most 128 objectives are supported"
        );
    }

    #[test]
    fn large_plan_groups_actions_and_leaves_one_way_sink_until_last() {
        let mut objectives = vec![
            Objective {
                node: 1,
                requires: vec![]
            };
            17
        ];
        objectives[8].node = 2;
        // The cheaper first leg to 1 would strand the ship there.
        let graph = edges(&[(0, 1, 1), (0, 2, 5), (2, 1, 3)]);
        let route = plan(3, &graph, 0, &objectives).unwrap();
        assert_eq!(route.total_cost, 8);
        assert_eq!(route.legs[0].objective, 8);
        assert_eq!(route.legs[1].path, [2, 1]);
        assert!(route.legs[2..].iter().all(|leg| leg.path == [1]));
        assert_eq!(route, plan(3, &graph, 0, &objectives).unwrap());
    }

    #[test]
    fn large_plan_prioritizes_total_cost_then_jumps_then_visits() {
        let mut objectives = vec![
            Objective {
                node: 1,
                requires: vec![]
            };
            17
        ];
        objectives[16].node = 2;
        let mut graph = edges(&[(0, 1, 9), (0, 2, 1), (2, 1, 1), (1, 2, 1)]);
        for edge in &mut graph[1..] {
            edge.is_jump = true;
        }
        // Two crossings beat an expensive direct flight to node 1.
        let route = plan(3, &graph, 0, &objectives).unwrap();
        assert_eq!((route.total_cost, route.total_jumps), (2, 2));
        assert_eq!(route.legs[0].objective, 16);

        // At equal cost, avoid crossing the system boundary twice.
        graph[0].cost = 1;
        let route = plan(3, &graph, 0, &objectives).unwrap();
        assert_eq!((route.total_cost, route.total_jumps), (2, 1));
        assert_eq!(route.legs[16].objective, 16);

        // With free travel, visiting node 2 first avoids a return to 1.
        for edge in &mut graph {
            edge.is_jump = false;
            edge.cost = 0;
        }
        objectives[0].requires = vec![16];
        let route = plan(3, &graph, 0, &objectives).unwrap();
        assert_eq!(route.legs[0].objective, 16);
        assert_eq!(
            route.legs.iter().filter(|leg| leg.path.len() > 1).count(),
            2
        );
    }

    #[test]
    fn large_plan_rejects_unreachable_invalid_and_cyclic_actions() {
        let mut objectives = vec![
            Objective {
                node: 0,
                requires: vec![]
            };
            17
        ];
        objectives[16].node = 1;
        assert!(plan(2, &[], 0, &objectives).is_err());
        objectives[16].node = 0;
        objectives[16].requires = vec![17];
        assert!(plan(2, &[], 0, &objectives).is_err());
        objectives[16].requires = vec![1];
        objectives[1].requires = vec![16];
        assert!(plan(2, &[], 0, &objectives).is_err());
    }

    #[test]
    fn large_plan_reports_total_cost_overflow() {
        let mut objectives = vec![
            Objective {
                node: 0,
                requires: vec![0]
            };
            17
        ];
        objectives[0] = Objective {
            node: 1,
            requires: vec![],
        };
        let graph = edges(&[(0, 1, u32::MAX), (1, 0, 1)]);
        assert_eq!(
            plan(2, &graph, 0, &objectives).unwrap_err(),
            "route cost overflow"
        );
    }

    /// A connected map of 24 sites, chains of three dependent actions between
    /// them, and sometimes a requested end. With `dead_end`, there is no way
    /// back from the last site, so some instances have no valid order.
    fn random_instance(
        random: &mut Random,
        count: usize,
        dead_end: bool,
    ) -> (Network, Vec<Objective>, Option<usize>) {
        let nodes = 24;
        let mut graph = Vec::new();
        for node in 1..nodes {
            let earlier = random.below(node);
            for (from, to) in [(earlier, node), (node, earlier)] {
                if !dead_end || from != nodes - 1 {
                    graph.push(TravelEdge {
                        from,
                        to,
                        cost: 1 + random.below(100) as u32,
                        is_jump: random.below(8) == 0,
                    });
                }
            }
        }
        let objectives = (0..count)
            .map(|i| Objective {
                node: random.below(nodes),
                requires: if i % 3 == 0 { vec![] } else { vec![i - 1] },
            })
            .collect();
        let end = (random.below(2) == 0).then(|| random.below(nodes - 1));
        (Network::new(nodes, &graph).unwrap(), objectives, end)
    }

    /// The (cost, jumps, visits) of an order, after checking that it is valid.
    fn checked_score(
        network: &Network,
        objectives: &[Objective],
        end: Option<usize>,
        order: &[usize],
    ) -> (u64, usize, usize) {
        let mut done = vec![false; objectives.len()];
        for &i in order {
            assert!(!done[i]);
            assert!(objectives[i].requires.iter().all(|&prior| done[prior]));
            done[i] = true;
        }
        assert!(done.iter().all(|&done| done));

        let mut from = 0;
        let mut total = (0, 0, 0);
        for to in order.iter().map(|&i| objectives[i].node).chain(end) {
            let (jumps, cost) = network.distance[from][to].unwrap();
            total.0 += u64::from(cost);
            total.1 += jumps;
            total.2 += usize::from(from != to);
            from = to;
        }
        total
    }

    #[test]
    fn large_search_matches_the_exact_order_on_small_plans() {
        let mut random = Random(1);
        let mut solved = 0;
        for round in 0..40 {
            let (network, objectives, end) = random_instance(&mut random, 10, round % 2 == 0);
            let exact = exact_order(0, &objectives, &network.distance, end, None);
            let large = large_order(0, &objectives, &network.distance, end);
            assert_eq!(exact.is_some(), large.is_some());
            if let (Some(exact), Some(large)) = (exact, large) {
                assert_eq!(
                    checked_score(&network, &objectives, end, &large),
                    checked_score(&network, &objectives, end, &exact)
                );
                solved += 1;
            }
        }
        assert!(solved >= 20, "only {solved} instances had a route");
    }

    #[test]
    fn large_search_is_valid_and_repeatable_beyond_the_exact_limit() {
        let mut random = Random(2);
        for count in [EXACT_OBJECTIVES + 1, 60, 128] {
            let (network, objectives, end) = random_instance(&mut random, count, false);
            let order = large_order(0, &objectives, &network.distance, end).unwrap();
            checked_score(&network, &objectives, end, &order);
            assert_eq!(
                Some(order),
                large_order(0, &objectives, &network.distance, end)
            );
        }
    }

    #[test]
    fn large_search_handles_128_legs_of_the_highest_cost() {
        let objectives: Vec<_> = (0..128)
            .map(|i| Objective {
                node: 1 - i % 2,
                requires: if i == 0 { vec![] } else { vec![i - 1] },
            })
            .collect();
        let network = Network::new(2, &edges(&[(0, 1, u32::MAX), (1, 0, u32::MAX)])).unwrap();
        let order = large_order(0, &objectives, &network.distance, Some(1)).unwrap();
        assert_eq!(
            checked_score(&network, &objectives, Some(1), &order),
            (129 * u64::from(u32::MAX), 0, 129)
        );
        assert_eq!(
            super::plan_to(&network, 0, &objectives, Some(1)).unwrap_err(),
            "route cost overflow"
        );
    }

    struct Hauls {
        network: Network,
        objectives: Vec<Objective>,
        end: Option<usize>,
        cargo: Cargo,
        /// First objective of each mission, and the total number last.
        missions: Vec<usize>,
    }

    /// Hauling missions on the map of [`random_instance`], some with cargo
    /// aboard, cargo of unknown size, or nowhere to deliver it.
    fn random_hauls(random: &mut Random, count: usize) -> Hauls {
        let (network, places, end) = random_instance(random, count, false);
        let mut objectives: Vec<Objective> = Vec::new();
        let mut changes = Vec::new();
        let mut missions = vec![0];
        let mut aboard = 0;
        while objectives.len() < count {
            let left = count - objectives.len();
            let stops = left.min(1 + random.below(5));
            let pickups = random.below(stops + 1);
            let first = objectives.len();
            let size = [0, 1, 4, 8, 32][random.below(5)];
            let mut held = 0;
            if pickups == 0 || random.below(6) == 0 {
                held = size * (stops - pickups).max(1) as i64;
                aboard += held;
            }
            for i in 0..stops {
                let change = if i < pickups {
                    size
                } else if i + 1 == stops {
                    -held
                } else {
                    -(held / 2)
                };
                held += change;
                changes.push(change);
                objectives.push(Objective {
                    node: places[first + i].node,
                    requires: if i < pickups {
                        vec![]
                    } else {
                        (first..first + pickups).collect()
                    },
                });
            }
            missions.push(objectives.len());
        }
        Hauls {
            network,
            objectives,
            end,
            cargo: Cargo {
                capacity: 0,
                aboard,
                changes,
            },
            missions,
        }
    }

    /// The peak load of an order that is valid but otherwise random.
    fn random_order_peak(random: &mut Random, objectives: &[Objective], cargo: &Cargo) -> u32 {
        let mut left: Vec<_> = (0..objectives.len()).collect();
        let mut order = Vec::new();
        while !left.is_empty() {
            let i = random.below(left.len());
            let mut requires = objectives[left[i]].requires.iter();
            if requires.all(|prior| order.contains(prior)) {
                order.push(left.swap_remove(i));
            }
        }
        u32::try_from(cargo.peak(&order)).unwrap()
    }

    /// The best score of all valid orders that fit, by trying them all.
    fn brute_force(
        network: &Network,
        objectives: &[Objective],
        end: Option<usize>,
        cargo: &Cargo,
        order: &mut Vec<usize>,
    ) -> Option<(u64, usize, usize)> {
        if cargo.peak(order) > i64::from(cargo.capacity) {
            return None;
        }
        if order.len() == objectives.len() {
            return Some(checked_score(network, objectives, end, order));
        }
        let mut best = None;
        for i in 0..objectives.len() {
            let mut requires = objectives[i].requires.iter();
            if !order.contains(&i) && requires.all(|prior| order.contains(prior)) {
                order.push(i);
                let score = brute_force(network, objectives, end, cargo, order);
                order.pop();
                best = best.into_iter().chain(score).min();
            }
        }
        best
    }

    #[test]
    fn limited_plans_match_brute_force() {
        let mut random = Random(3);
        let (mut limited, mut impossible) = (0, 0);
        for round in 0..240 {
            let count = 1 + round % 7;
            let Hauls {
                network,
                objectives,
                end,
                mut cargo,
                ..
            } = random_hauls(&mut random, count);
            // Around the edge of what is possible.
            let peak = random_order_peak(&mut random, &objectives, &cargo);
            cargo.capacity = peak.saturating_sub(random.below(3) as u32);

            let expected = brute_force(&network, &objectives, end, &cargo, &mut Vec::new());
            let free = exact_order(0, &objectives, &network.distance, end, None).unwrap();
            let (route, fit) = plan_with_cargo(&network, 0, &objectives, end, &cargo).unwrap();
            let order: Vec<_> = route.legs.iter().map(|leg| leg.objective).collect();
            let score = checked_score(&network, &objectives, end, &order);
            assert_eq!(i64::from(fit.peak), cargo.peak(&order));
            assert_eq!(fit.fits, fit.peak <= cargo.capacity);
            assert_eq!(fit.fits, expected.is_some());
            let free_score = checked_score(&network, &objectives, end, &free);
            assert_eq!(score, expected.unwrap_or(free_score));
            limited += usize::from(fit.fits && score != free_score);
            impossible += usize::from(!fit.fits);

            // The search for larger plans is as good at this size.
            let distance = &network.distance;
            let large = large_order_within(0, &objectives, distance, end, &cargo, &free);
            let large = large.filter(|_| i64::from(cargo.capacity) >= cargo.aboard);
            if let Some(order) = &large {
                assert!(cargo.holds(cargo.peak(order)));
            }
            let large = large.map(|order| checked_score(&network, &objectives, end, &order));
            assert_eq!(large, expected);
        }
        assert!(limited >= 10, "only {limited} were limited by space");
        assert!(impossible >= 20, "only {impossible} did not fit");
    }

    #[test]
    fn large_limited_search_is_close_to_the_exact_order() {
        let mut random = Random(4);
        let (mut total, mut best_total) = (0, 0);
        for _ in 0..20 {
            let Hauls {
                network,
                objectives,
                end,
                mut cargo,
                ..
            } = random_hauls(&mut random, 12);
            cargo.capacity = (0..4)
                .map(|_| random_order_peak(&mut random, &objectives, &cargo))
                .min()
                .unwrap();
            let distance = &network.distance;
            let free = large_order(0, &objectives, distance, end).unwrap();
            let exact = exact_order(0, &objectives, distance, end, Some(&cargo)).unwrap();
            let large = large_order_within(0, &objectives, distance, end, &cargo, &free).unwrap();
            assert!(cargo.holds(cargo.peak(&large)));
            let exact = checked_score(&network, &objectives, end, &exact);
            let large = checked_score(&network, &objectives, end, &large);
            assert!(large >= exact);
            total += large.0;
            best_total += exact.0;
        }
        assert!(total * 100 <= best_total * 101, "{total} for {best_total}");
    }

    #[test]
    fn large_plans_fit_whenever_some_order_does() {
        let mut random = Random(5);
        for round in 0..12 {
            let count = [EXACT_OBJECTIVES + 1, 40, 64, 128][round % 4];
            let Hauls {
                network,
                objectives,
                end,
                mut cargo,
                missions,
            } = random_hauls(&mut random, count);
            // The tightest of some orders that finish one mission after another.
            let peaks = (0..50).map(|_| {
                let mut starts: Vec<_> = (0..missions.len() - 1).collect();
                let mut order = Vec::new();
                while !starts.is_empty() {
                    let mission = starts.swap_remove(random.below(starts.len()));
                    order.extend(missions[mission]..missions[mission + 1]);
                }
                u32::try_from(cargo.peak(&order)).unwrap()
            });
            cargo.capacity = peaks.min().unwrap();
            let plan =
                |cargo: &Cargo| plan_with_cargo(&network, 0, &objectives, end, cargo).unwrap();
            let (route, fit) = plan(&cargo);
            assert!(fit.fits);
            let order: Vec<_> = route.legs.iter().map(|leg| leg.objective).collect();
            checked_score(&network, &objectives, end, &order);
            assert_eq!(cargo.peak(&order), i64::from(fit.peak));
            assert_eq!(plan(&cargo).0, route);
        }
    }

    #[test]
    fn large_plan_drops_cargo_before_collecting_more() {
        // Ten full shiploads, and one mission that is aboard already.
        let mut objectives = vec![Objective {
            node: 2,
            requires: vec![],
        }];
        let mut changes = vec![-64];
        for i in 0..10 {
            objectives.push(Objective {
                node: 0,
                requires: vec![],
            });
            objectives.push(Objective {
                node: 1,
                requires: vec![2 * i + 1],
            });
            changes.extend([64, -64]);
        }
        let network = Network::new(
            3,
            &edges(&[
                (0, 1, 5),
                (1, 0, 5),
                (0, 2, 1),
                (2, 0, 1),
                (1, 2, 9),
                (2, 1, 9),
            ]),
        )
        .unwrap();
        let mut cargo = Cargo {
            capacity: 64,
            aboard: 64,
            changes,
        };
        let plan = |cargo: &Cargo| plan_with_cargo(&network, 0, &objectives, None, cargo).unwrap();
        let (route, fit) = plan(&cargo);
        assert_eq!((fit.peak, fit.fits), (64, true));
        assert_eq!(route.legs[0].objective, 0);
        // Out and back to 2, then ten trips to 1 with nine returns.
        assert_eq!(route.total_cost, 2 + 19 * 5);

        // Without enough space the plan is the one without a limit.
        cargo.capacity = 63;
        let (route, fit) = plan(&cargo);
        assert!(!fit.fits && fit.peak > 63);
        let free = super::plan_to(&network, 0, &objectives, None).unwrap();
        assert_eq!(route.total_cost, free.total_cost);
        assert_eq!(route.total_jumps, free.total_jumps);
    }

    #[test]
    fn a_stop_unloads_before_it_loads() {
        let objectives = [
            Objective {
                node: 1,
                requires: vec![],
            },
            Objective {
                node: 1,
                requires: vec![],
            },
            Objective {
                node: 2,
                requires: vec![0],
            },
        ];
        let network = Network::new(3, &edges(&[(0, 1, 1), (1, 2, 1)])).unwrap();
        let mut cargo = Cargo {
            capacity: 1000,
            aboard: 10,
            changes: vec![8, -10, -8],
        };
        for capacity in [1000, 10] {
            cargo.capacity = capacity;
            let (route, fit) = plan_with_cargo(&network, 0, &objectives, None, &cargo).unwrap();
            let order: Vec<_> = route.legs.iter().map(|leg| leg.objective).collect();
            assert_eq!(order, [1, 0, 2]);
            assert_eq!((fit.peak, fit.fits), (10, true));
        }
        // What is aboard already needs more than the ship has.
        cargo.capacity = 9;
        let (_, fit) = plan_with_cargo(&network, 0, &objectives, None, &cargo).unwrap();
        assert_eq!((fit.peak, fit.fits), (10, false));

        let nothing = Cargo {
            changes: vec![],
            ..cargo
        };
        let (route, fit) = plan_with_cargo(&network, 0, &[], Some(2), &nothing).unwrap();
        assert_eq!(route.total_cost, 2);
        assert_eq!((fit.peak, fit.fits), (10, false));
    }

    #[test]
    fn extreme_loads_do_not_overflow() {
        for count in [2, 128] {
            let objectives: Vec<_> = (0..count)
                .map(|i| Objective {
                    node: 0,
                    requires: if i % 2 == 0 { vec![] } else { vec![i - 1] },
                })
                .collect();
            let network = Network::new(1, &[]).unwrap();
            let most = i64::from(u32::MAX);
            let mut cargo = Cargo {
                capacity: u32::MAX,
                aboard: 0,
                changes: (0..count as i64)
                    .map(|i| most - 2 * most * (i % 2))
                    .collect(),
            };
            let plan = |cargo: &Cargo| plan_with_cargo(&network, 0, &objectives, None, cargo);
            assert!(plan(&cargo).unwrap().1.fits);
            cargo.aboard = 100_000 * most;
            let (_, fit) = plan(&cargo).unwrap();
            assert_eq!((fit.peak, fit.fits), (u32::MAX, false));
            // More unloaded than there is just leaves the ship empty.
            cargo.aboard = 0;
            cargo.changes.fill(-most);
            assert_eq!(plan(&cargo).unwrap().1.peak, 0);
        }
    }
}
