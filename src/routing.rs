use serde::Serialize;

/// Maximum number of pending pickup and delivery actions in a plan.
pub const MAX_OBJECTIVES: usize = u128::BITS as usize;
/// Only small plans use the exponential subset dynamic program.
pub const EXACT_OBJECTIVES: usize = 16;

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

/// Plans all objectives in dependency order. Orders are optimal through
/// [`EXACT_OBJECTIVES`], then use bounded multi-start search and local improvement.
///
/// Each leg first minimizes jump edges (system crossings), then minimizes its
/// weighted travel cost. Cargo ordering minimizes total cost, then jump count,
/// then distinct visits. The returned paths include intermediate graph nodes.
#[cfg(test)]
pub fn plan(
    node_count: usize,
    edges: &[TravelEdge],
    start: usize,
    objectives: &[Objective],
) -> Result<Route, String> {
    plan_to(node_count, edges, start, objectives, None)
}

/// Plans cargo objectives and optionally minimizes the final leg to `end`.
pub fn plan_to(
    node_count: usize,
    edges: &[TravelEdge],
    start: usize,
    objectives: &[Objective],
    end: Option<usize>,
) -> Result<Route, String> {
    if node_count == 0 || start >= node_count {
        return Err("start node is outside the graph".into());
    }
    if objectives.len() > MAX_OBJECTIVES {
        return Err(format!("at most {MAX_OBJECTIVES} objectives are supported"));
    }
    for edge in edges {
        if edge.from >= node_count || edge.to >= node_count {
            return Err("edge endpoint is outside the graph".into());
        }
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

    let count = objectives.len();
    let order = if count == 0 {
        Some(Vec::new())
    } else if count <= EXACT_OBJECTIVES {
        exact_order(start, objectives, &distance, end)
    } else {
        large_order(start, objectives, &distance, end)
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
        let path = reconstruct_path(&next, from, to)?;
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
            path: reconstruct_path(&next, from, to)?,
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

fn large_order(
    start: usize,
    objectives: &[Objective],
    distance: &Distances,
    end: Option<usize>,
) -> Option<Vec<usize>> {
    let count = objectives.len();
    // One bit per action, never a table indexed by subsets. On directed maps,
    // anything we cannot reach after visiting a node must also be done first.
    let mut required = vec![0u128; count];
    for (i, objective) in objectives.iter().enumerate() {
        for &prior in &objective.requires {
            required[i] |= 1u128 << prior;
        }
        for (j, other) in objectives.iter().enumerate() {
            if distance[objective.node][other.node].is_none() {
                required[i] |= 1u128 << j;
            }
        }
    }

    // Compare whole routes by the same priorities as exact_order. The wider
    // cost fits 128 u32 legs, including trials too expensive to return.
    let score = |order: &[usize]| {
        let mut from = start;
        let mut total = (0u64, 0usize, 0usize);
        for &i in order {
            let to = objectives[i].node;
            let (jumps, cost) = distance[from][to]?;
            total.0 += u64::from(cost);
            total.1 = total.1.checked_add(jumps)?;
            total.2 += usize::from(from != to);
            from = to;
        }
        if let Some(node) = end {
            let (jumps, cost) = distance[from][node]?;
            total.0 += u64::from(cost);
            total.1 = total.1.checked_add(jumps)?;
            total.2 += usize::from(from != node);
        }
        Some(total)
    };

    // Try each feasible first action, then greedily take the cheapest ready
    // action. A cycle leaves no ready action before the order is complete.
    let mut best = None;
    for first in 0..count {
        if required[first] != 0 || distance[start][objectives[first].node].is_none() {
            continue;
        }
        let mut order = Vec::with_capacity(count);
        order.push(first);
        let mut done = 1u128 << first;
        let mut from = objectives[first].node;
        while order.len() < count {
            let candidate = (0..count)
                .filter(|&i| done & (1u128 << i) == 0 && required[i] & !done == 0)
                .min_by_key(|&i| {
                    let to = objectives[i].node;
                    // An unreachable action would have been required before
                    // the current one, so all remaining legs are reachable.
                    let (jumps, cost) = distance[from][to].unwrap();
                    (cost, jumps, from != to, i)
                })?;
            order.push(candidate);
            done |= 1u128 << candidate;
            from = objectives[candidate].node;
        }
        let trial = score(&order)?;
        if best.as_ref().is_none_or(|(old, _)| trial < *old) {
            best = Some((trial, order));
        }
    }
    let (mut best_score, mut order) = best?;

    // Relocate each action between its final prerequisite and its first
    // dependent. Two sweeps keep the entire search bounded by O(count^3).
    for _ in 0..2 {
        let before = best_score;
        for item in 0..count {
            let mut best_pos = order.iter().position(|&i| i == item)?;
            order.remove(best_pos);
            let mut done = 0u128;
            for pos in 0..=order.len() {
                if required[item] & !done == 0 {
                    order.insert(pos, item);
                    if let Some(trial) = score(&order)
                        && trial < best_score
                    {
                        best_score = trial;
                        best_pos = pos;
                    }
                    order.remove(pos);
                }
                let Some(&next) = order.get(pos) else { break };
                if required[next] & (1u128 << item) != 0 {
                    break;
                }
                done |= 1u128 << next;
            }
            order.insert(best_pos, item);
        }
        if best_score == before {
            break;
        }
    }
    Some(order)
}

#[cfg(test)]
mod tests {
    use super::{Objective, TravelEdge, plan, plan_to};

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
}
