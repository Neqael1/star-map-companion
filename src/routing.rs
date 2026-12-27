use serde::Serialize;

/// Maximum number of pending pickup and delivery actions in a plan.
pub const MAX_OBJECTIVES: usize = u128::BITS as usize;
/// Only small plans use the exponential subset dynamic program.
pub const EXACT_OBJECTIVES: usize = 16;

/// Rounds of ruin and recreate that [`large_order`] spends on every plan.
const SEARCH_ROUNDS: usize = 5_000;
/// Most actions taken out of the order in one of those rounds.
const MAX_REMOVED: usize = 32;

/// Best (jumps, cost) for every pair of nodes, or `None` if unreachable.
type Distances = [Vec<Option<(usize, u32)>>];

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
    let Network { distance, next } = network;
    let node_count = distance.len();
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

    let count = objectives.len();
    let order = if count == 0 {
        Some(Vec::new())
    } else if count <= EXACT_OBJECTIVES {
        exact_order(start, objectives, distance, end)
    } else {
        large_order(start, objectives, distance, end)
    }
    .ok_or_else(|| {
        if end.is_some() {
            "no route satisfies the dependencies, graph connectivity, and desired end location"
                .to_string()
        } else {
            "no route satisfies the dependencies and graph connectivity".to_string()
        }
    })?;

    let mut legs = Vec::with_capacity(count);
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
) -> Option<Vec<usize>> {
    let count = objectives.len();
    let state_count = 1usize << count;
    // Cost remains the primary cargo-ordering objective. Resolve cost ties by
    // jump count, then group actions at the same physical stop where possible.
    let mut scores = vec![vec![None::<(u32, usize, usize)>; count]; state_count];
    let mut previous = vec![vec![None::<usize>; count]; state_count];
    for objective in 0..count {
        if objectives[objective].requires.is_empty()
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

    let full = state_count - 1;
    let (mut last, _) = (0..count)
        .filter_map(|last| {
            let (cost, jumps, visits) = scores[full][last]?;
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
        .min_by_key(|&(last, score)| (score, last))?;

    let mut order = Vec::with_capacity(count);
    let mut mask = full;
    loop {
        order.push(last);
        let bit = 1 << last;
        let prior = previous[mask][last];
        mask ^= bit;
        let Some(prior) = prior else { break };
        last = prior;
    }
    order.reverse();
    Some(order)
}

/// A route score that adds and compares like exact_order's (cost, jumps, visits)
/// tuple, packed into one integer. The fields cannot run into each other: 129
/// legs cost under 2^40, and jumps are bounded by the size of the graph.
type Score = i128;
/// Outweighs any possible route, while leaving room to add several.
const UNREACHABLE: Score = 1 << 110;

/// A search over orders of up to 128 actions. Orders are bracketed by the start
/// and end, which are numbered `count` and `count + 1`, so that every action
/// has a neighbor on both sides.
struct OrderSearch {
    count: usize,
    /// Every action that must be done earlier, directly or indirectly, one bit
    /// each. Any order that respects these is also reachable leg by leg.
    required: Vec<u128>,
    /// Score of the leg between each pair, indexed by [`OrderSearch::leg`].
    legs: Vec<Score>,
}

impl OrderSearch {
    /// Returns `None` if the dependencies are cyclic.
    fn new(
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

    fn leg(&self, from: usize, to: usize) -> Score {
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
    fn cheapest_position(&self, order: &[usize], present: u128, item: usize) -> (usize, Score) {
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
    /// optima, but the result is never worse than the given order.
    fn ruin_and_recreate(&self, order: Vec<usize>) -> Vec<usize> {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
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

/// Xorshift generator with a fixed seed, so that equal requests get equal plans.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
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
    order = search.ruin_and_recreate(order);
    // Only the first and last legs can be unreachable here.
    let reachable = search.score(&order) < UNREACHABLE;
    reachable.then(|| order[1..=objectives.len()].to_vec())
}

#[cfg(test)]
mod tests {
    use super::{
        EXACT_OBJECTIVES, Network, Objective, Random, Route, TravelEdge, exact_order, large_order,
        plan,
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
            let exact = exact_order(0, &objectives, &network.distance, end);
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
}
