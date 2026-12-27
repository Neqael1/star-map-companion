use serde::{Deserialize, Serialize};

use crate::routing::{self, Objective};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Pickup,
    Delivery,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pickup {
    pub location: String,
    #[serde(default)]
    pub completed: bool,
    /// SCU handled here, 0 if unknown.
    #[serde(default)]
    pub load: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Delivery {
    pub location: String,
    #[serde(default)]
    pub completed: bool,
    /// SCU handled here, 0 if unknown.
    #[serde(default)]
    pub load: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Mission {
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_included")]
    pub included: bool,
    /// Legacy single pickup field. Kept for mission queues saved by earlier app versions.
    #[serde(default)]
    pub pickup: Option<String>,
    /// Additional pickup locations for multi-pickup hauling contracts.
    #[serde(default)]
    pub pickups: Vec<Pickup>,
    #[serde(default)]
    pub delivery: Option<String>,
    /// Additional delivery destinations for multi-destination contracts.
    #[serde(default)]
    pub deliveries: Vec<Delivery>,
    #[serde(default)]
    pub picked_up: bool,
    #[serde(default)]
    pub delivered: bool,
    /// SCU of this mission that is on the ship now.
    #[serde(default)]
    pub aboard: u32,
}

fn default_included() -> bool {
    true
}

/// The pending stops of all included missions, in mission order.
///
/// A mission never drops more than it has: where its deliveries add up to more
/// than what is aboard and still to be collected, the later ones drop less. So
/// a load never falls below zero, and no space is counted as free that isn't.
/// Cargo without a delivery stays aboard.
pub fn objectives(
    missions: &[Mission],
    lookup: impl Fn(&str) -> Result<usize, String>,
) -> Result<PlanObjectives, String> {
    let mut objectives = Vec::new();
    let mut labels = Vec::new();
    let mut changes = Vec::new();

    for (mission_index, mission) in missions.iter().enumerate() {
        if !mission.included {
            continue;
        }
        let mut pickups = Vec::new();
        if let Some(location) = &mission.pickup {
            pickups.push((location, mission.picked_up, 0));
        }
        for pickup in &mission.pickups {
            pickups.push((&pickup.location, pickup.completed, pickup.load));
        }

        let pickup_nodes = pending_loads(pickups, &lookup)?;

        let mut deliveries = Vec::new();
        if let Some(location) = &mission.delivery {
            deliveries.push((location, mission.delivered, 0));
        }
        for delivery in &mission.deliveries {
            deliveries.push((&delivery.location, delivery.completed, delivery.load));
        }

        let delivery_nodes = pending_loads(deliveries, &lookup)?;

        if delivery_nodes.is_empty() && pickup_nodes.is_empty() {
            return Err(format!(
                "Mission {} needs a pickup or delivery.",
                mission_index + 1
            ));
        }
        let first_pickup = objectives.len();
        let mut held = i64::from(mission.aboard);
        for (node, pending) in pickup_nodes {
            if let Some(load) = pending {
                objectives.push(Objective {
                    node,
                    requires: vec![],
                });
                labels.push((mission_index, Action::Pickup));
                changes.push(load);
                held += load;
            }
        }
        let pending_pickups: Vec<usize> = (first_pickup..objectives.len()).collect();
        // The game can complete one delivery while a pickup for another is still open.
        for (node, pending) in delivery_nodes {
            if let Some(load) = pending {
                let requires = pending_pickups.clone();
                objectives.push(Objective { node, requires });
                labels.push((mission_index, Action::Delivery));
                let dropped = load.min(held);
                changes.push(-dropped);
                held -= dropped;
            }
        }
    }

    if objectives.len() > routing::MAX_OBJECTIVES {
        return Err(format!(
            "At most {} pending mission stops are supported.",
            routing::MAX_OBJECTIVES
        ));
    }

    Ok((objectives, labels, changes))
}

/// The objectives, the mission and action of each, and the SCU each one adds to
/// the ship, negative for deliveries.
type PlanObjectives = (Vec<Objective>, Vec<(usize, Action)>, Vec<i64>);

/// Merges stops at the same place. Each comes with the load of its unfinished
/// entries, or `None` if all are finished.
fn pending_loads(
    stops: Vec<(&String, bool, u32)>,
    lookup: impl Fn(&str) -> Result<usize, String>,
) -> Result<Vec<(usize, Option<i64>)>, String> {
    let mut nodes: Vec<(usize, Option<i64>)> = Vec::new();
    for (location, completed, load) in stops {
        let node = lookup(location)?;
        let index = nodes.iter().position(|&(seen, _)| seen == node);
        let index = index.unwrap_or_else(|| {
            nodes.push((node, None));
            nodes.len() - 1
        });
        if !completed {
            *nodes[index].1.get_or_insert(0) += i64::from(load);
        }
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::{Action, Mission, objectives};
    use crate::routing;

    fn lookup(location: &str) -> Result<usize, String> {
        [
            "start",
            "pickup-a",
            "pickup-b",
            "pickup-c",
            "delivery",
            "delivery-a",
            "delivery-b",
            "delivery-c",
            "delivery-d",
        ]
        .iter()
        .position(|candidate| *candidate == location)
        .ok_or_else(|| format!("unknown location: {location}"))
    }

    #[test]
    fn multi_pickup_delivery_depends_on_every_pending_pickup() {
        let mission = Mission {
            title: "Four pickups".into(),
            included: true,
            pickups: vec![
                super::Pickup {
                    location: "pickup-a".into(),
                    completed: false,
                    load: 0,
                },
                super::Pickup {
                    location: "pickup-b".into(),
                    completed: true,
                    load: 0,
                },
                super::Pickup {
                    location: "pickup-c".into(),
                    completed: false,
                    load: 0,
                },
            ],
            delivery: Some("delivery".into()),
            ..serde_json::from_str("{}").unwrap()
        };
        let (items, labels, _) = objectives(&[mission], lookup).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[2].requires, [0, 1]);
        assert_eq!(
            labels,
            [
                (0, Action::Pickup),
                (0, Action::Pickup),
                (0, Action::Delivery)
            ]
        );
        let edges = [(0, 1, 1), (1, 2, 2), (2, 3, 2), (3, 4, 1), (1, 4, 9)]
            .into_iter()
            .map(|(from, to, cost)| routing::TravelEdge {
                from,
                to,
                cost,
                is_jump: false,
            })
            .collect::<Vec<_>>();
        let route = routing::plan(5, &edges, 0, &items).unwrap();
        assert_eq!(route.legs.last().unwrap().objective, 2);
    }

    #[test]
    fn legacy_single_pickup_and_delivery_still_deserialize() {
        let mission: Mission = serde_json::from_str(
            r#"{"title":"Legacy","pickup":"pickup-a","delivery":"delivery","picked_up":false}"#,
        )
        .unwrap();
        let (items, labels, _) = objectives(&[mission], lookup).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].requires, [0]);
        assert_eq!(labels, [(0, Action::Pickup), (0, Action::Delivery)]);
    }

    #[test]
    fn single_pickup_to_four_deliveries_requires_pickup_for_each_destination() {
        let mission: Mission = serde_json::from_str(
            r#"{
                "title":"SingleToMulti4",
                "pickup":"pickup-a",
                "deliveries":[
                    {"location":"delivery-a"},
                    {"location":"delivery-b"},
                    {"location":"delivery-c"},
                    {"location":"delivery-d"}
                ]
            }"#,
        )
        .unwrap();
        let (items, labels, _) = objectives(&[mission], lookup).unwrap();

        assert_eq!(items.len(), 5);
        assert_eq!(items[0].node, 1);
        assert!(items[1..].iter().all(|item| item.requires == [0]));
        assert_eq!(
            labels
                .iter()
                .filter(|(_, action)| *action == Action::Pickup)
                .count(),
            1
        );
        assert_eq!(
            labels
                .iter()
                .filter(|(_, action)| *action == Action::Delivery)
                .count(),
            4
        );
    }

    #[test]
    fn legacy_delivery_and_delivered_fields_migrate_into_delivery_objectives() {
        let pending: Mission = serde_json::from_str(
            r#"{"pickup":"pickup-a","delivery":"delivery","picked_up":false,"delivered":false}"#,
        )
        .unwrap();
        assert!(pending.deliveries.is_empty());
        let (items, labels, _) = objectives(&[pending], lookup).unwrap();
        assert_eq!(labels, [(0, Action::Pickup), (0, Action::Delivery)]);
        assert_eq!(items[1].requires, [0]);

        let completed: Mission = serde_json::from_str(
            r#"{"pickup":"pickup-a","delivery":"delivery","picked_up":true,"delivered":true}"#,
        )
        .unwrap();
        let (items, labels, _) = objectives(&[completed], lookup).unwrap();
        assert!(items.is_empty());
        assert!(labels.is_empty());
    }

    #[test]
    fn delivery_nodes_are_deduplicated_and_a_completed_delivery_leaves_pickups_open() {
        let duplicate: Mission = serde_json::from_str(
            r#"{"deliveries":[{"location":"delivery","completed":true},{"location":"delivery"}]}"#,
        )
        .unwrap();
        let (items, labels, _) = objectives(&[duplicate], lookup).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(labels, [(0, Action::Delivery)]);

        let partial: Mission = serde_json::from_str(
            r#"{"pickup":"pickup-a","deliveries":[{"location":"delivery-a","completed":true},{"location":"delivery-b"}]}"#,
        )
        .unwrap();
        let (items, labels, _) = objectives(&[partial], lookup).unwrap();
        assert_eq!(labels, [(0, Action::Pickup), (0, Action::Delivery)]);
        assert_eq!(items[1].requires, [0]);
    }

    #[test]
    fn co_located_pickups_are_collated_and_stay_pending_if_any_is_unfinished() {
        let mission: Mission = serde_json::from_str(
            r#"{"pickups":[{"location":"pickup-a","completed":true},{"location":"pickup-a"}],"delivery":"delivery"}"#,
        )
        .unwrap();
        let (items, _, _) = objectives(&[mission], lookup).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].node, 1);
        assert_eq!(items[1].requires, [0]);
    }

    #[test]
    fn loads_count_pending_stops_only_and_drop_no_more_than_there_is() {
        let mission: Mission = serde_json::from_str(
            r#"{
                "aboard": 10,
                "pickups": [
                    {"location":"pickup-a","load":4},
                    {"location":"pickup-b","load":50,"completed":true},
                    {"location":"pickup-a","load":2},
                    {"location":"pickup-a","load":70,"completed":true},
                    {"location":"pickup-c"}
                ],
                "deliveries": [
                    {"location":"delivery-a","load":9},
                    {"location":"delivery-b","load":30,"completed":true},
                    {"location":"delivery-c","load":8},
                    {"location":"delivery-d","load":4294967295}
                ]
            }"#,
        )
        .unwrap();
        let (items, _, changes) = objectives(&[mission.clone(), mission], lookup).unwrap();
        assert_eq!(items.len(), 10);
        assert_eq!(changes, [6, 0, -9, -7, 0, 6, 0, -9, -7, 0]);
    }
}
