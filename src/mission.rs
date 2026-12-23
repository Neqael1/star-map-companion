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
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Delivery {
    pub location: String,
    #[serde(default)]
    pub completed: bool,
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
}

fn default_included() -> bool {
    true
}

pub fn objectives(
    missions: &[Mission],
    lookup: impl Fn(&str) -> Result<usize, String>,
) -> Result<PlanObjectives, String> {
    let mut objectives = Vec::new();
    let mut labels = Vec::new();

    for (mission_index, mission) in missions.iter().enumerate() {
        if !mission.included {
            continue;
        }
        let mut pickups = Vec::new();
        if let Some(location) = &mission.pickup {
            pickups.push((location, mission.picked_up));
        }
        for pickup in &mission.pickups {
            pickups.push((&pickup.location, pickup.completed));
        }

        let mut pickup_nodes: Vec<(usize, bool)> = Vec::new();
        for (location, completed) in pickups {
            let node = lookup(location)?;
            if let Some((_, pending)) = pickup_nodes.iter_mut().find(|(seen, _)| *seen == node) {
                *pending |= !completed;
            } else {
                pickup_nodes.push((node, !completed));
            }
        }

        let mut deliveries = Vec::new();
        if let Some(location) = &mission.delivery {
            deliveries.push((location, mission.delivered));
        }
        for delivery in &mission.deliveries {
            deliveries.push((&delivery.location, delivery.completed));
        }

        let mut delivery_nodes: Vec<(usize, bool, bool)> = Vec::new();
        for (location, completed) in deliveries {
            let node = lookup(location)?;
            if let Some((_, pending, has_completed)) =
                delivery_nodes.iter_mut().find(|(seen, _, _)| *seen == node)
            {
                *pending |= !completed;
                *has_completed |= completed;
            } else {
                delivery_nodes.push((node, !completed, completed));
            }
        }

        if delivery_nodes.is_empty() && pickup_nodes.is_empty() {
            return Err(format!(
                "Mission {} needs a pickup or delivery.",
                mission_index + 1
            ));
        }
        let first_pickup = objectives.len();
        for (node, pending) in pickup_nodes {
            if pending {
                objectives.push(Objective {
                    node,
                    requires: vec![],
                });
                labels.push((mission_index, Action::Pickup));
            }
        }
        let pending_pickups: Vec<usize> = (first_pickup..objectives.len()).collect();
        for (node, pending, has_completed) in delivery_nodes {
            if has_completed && !pending_pickups.is_empty() {
                return Err(format!(
                    "Mission {} must be picked up before delivery.",
                    mission_index + 1
                ));
            }
            if pending {
                let requires = pending_pickups.clone();
                objectives.push(Objective { node, requires });
                labels.push((mission_index, Action::Delivery));
            }
        }
    }

    if objectives.len() > routing::MAX_OBJECTIVES {
        return Err(format!(
            "At most {} pending mission stops are supported.",
            routing::MAX_OBJECTIVES
        ));
    }

    Ok((objectives, labels))
}

type PlanObjectives = (Vec<Objective>, Vec<(usize, Action)>);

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
                },
                super::Pickup {
                    location: "pickup-b".into(),
                    completed: true,
                },
                super::Pickup {
                    location: "pickup-c".into(),
                    completed: false,
                },
            ],
            delivery: Some("delivery".into()),
            ..serde_json::from_str("{}").unwrap()
        };
        let (items, labels) = objectives(&[mission], lookup).unwrap();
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
        let (items, labels) = objectives(&[mission], lookup).unwrap();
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
        let (items, labels) = objectives(&[mission], lookup).unwrap();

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
        let (items, labels) = objectives(&[pending], lookup).unwrap();
        assert_eq!(labels, [(0, Action::Pickup), (0, Action::Delivery)]);
        assert_eq!(items[1].requires, [0]);

        let completed: Mission = serde_json::from_str(
            r#"{"pickup":"pickup-a","delivery":"delivery","picked_up":true,"delivered":true}"#,
        )
        .unwrap();
        let (items, labels) = objectives(&[completed], lookup).unwrap();
        assert!(items.is_empty());
        assert!(labels.is_empty());
    }

    #[test]
    fn delivery_nodes_are_deduplicated_and_completed_delivery_requires_pickups_done() {
        let duplicate: Mission = serde_json::from_str(
            r#"{"deliveries":[{"location":"delivery","completed":true},{"location":"delivery"}]}"#,
        )
        .unwrap();
        let (items, labels) = objectives(&[duplicate], lookup).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(labels, [(0, Action::Delivery)]);

        let invalid: Mission = serde_json::from_str(
            r#"{"pickup":"pickup-a","deliveries":[{"location":"delivery","completed":true}]}"#,
        )
        .unwrap();
        assert!(objectives(&[invalid], lookup).is_err());
    }

    #[test]
    fn co_located_pickups_are_collated_and_stay_pending_if_any_is_unfinished() {
        let mission: Mission = serde_json::from_str(
            r#"{"pickups":[{"location":"pickup-a","completed":true},{"location":"pickup-a"}],"delivery":"delivery"}"#,
        )
        .unwrap();
        let (items, _) = objectives(&[mission], lookup).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].node, 1);
        assert_eq!(items[1].requires, [0]);
    }
}
