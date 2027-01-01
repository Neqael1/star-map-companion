//! How the player and what they fly are doing, for the status board.
//!
//! The game sends far more than that, many times a second. Only whole numbers
//! are made of it, so that most frames change nothing. What the game doesn't
//! say, or says as something that is no number, isn't known: never zero.
use serde::{Deserialize, Serialize};

use crate::{
    community::plain,
    telemetry::{ActorFrame, Frame, Gauge, VehicleState, WeaponsFrame},
};

const TEXT_LIMIT: usize = 80;
/// More than any ship carries, and any journey takes.
const COUNT_LIMIT: u32 = 9_999;
const ETA_LIMIT: f32 = 86_400.0;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Vitals {
    /// What the player controls now.
    pub vehicle: Option<Vehicle>,
    /// `None` while there is no player, as in the menu.
    pub player: Option<Player>,
}

impl Vitals {
    /// Those of somebody else, as a server says them. `None` for what no app sends.
    pub fn checked(mut self) -> Option<Self> {
        let is_percent = |part: Option<u8>| part.is_none_or(|part| part <= 100);
        let is_count = |count: Option<u32>| count.is_none_or(|count| count <= COUNT_LIMIT);
        if let Some(it) = &mut self.vehicle {
            it.name = plain(&it.name, TEXT_LIMIT);
            it.class = plain(&it.class, TEXT_LIMIT);
            let faces = it
                .shields
                .as_ref()
                .and_then(|shields| shields.faces.as_ref());
            let has_sides = faces.is_none_or(|faces| {
                matches!(faces.len(), 1 | 2 | 4) && faces.iter().all(|face| *face <= 100)
            });
            let level = it.shields.as_ref().and_then(|shields| shields.level);
            let guns = it.weapons.as_ref();
            let is_right = !it.name.is_empty()
                && [it.health, level].into_iter().all(is_percent)
                && has_sides
                && it.warnings.as_ref().is_none_or(|all| all.len() <= 10)
                && is_count(it.decoys)
                && is_count(it.noise)
                && is_count(guns.map(|guns| guns.ready))
                && is_count(guns.map(|guns| guns.total));
            if !is_right {
                return None;
            }
            if let Some(quantum) = &mut it.quantum {
                let destination = quantum.destination.take();
                let destination = destination.map(|name| plain(&name, TEXT_LIMIT));
                quantum.destination = destination.filter(|name| !name.is_empty());
                quantum.eta = quantum
                    .eta
                    .filter(|eta| f64::from(*eta) <= f64::from(ETA_LIMIT));
            }
        }
        let is_right = self.player.as_ref().is_none_or(|it| {
            let parts = [it.health, it.oxygen, it.hunger, it.thirst];
            parts.into_iter().all(is_percent)
        });
        is_right.then_some(self)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Vehicle {
    pub name: String,
    pub class: String,
    pub kind: Option<Kind>,
    /// Like all of these, from 0 to 100.
    pub health: Option<u8>,
    pub shields: Option<Shields>,
    /// The panel lights that show a problem. `None` if there is no panel.
    pub warnings: Option<Vec<Warning>>,
    pub decoys: Option<u32>,
    pub noise: Option<u32>,
    pub weapons: Option<Weapons>,
    pub landed: Option<bool>,
    pub mode: Option<Mode>,
    pub quantum: Option<Quantum>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ship,
    Ground,
    Hover,
    Boat,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Shields {
    pub level: Option<u8>,
    /// All around, or front and back, or front, back, left and right.
    pub faces: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Warning {
    Missile,
    Hit,
    Proximity,
    Power,
    Weapons,
    Thrusters,
    Shields,
    Cooling,
    Quantum,
    Radar,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Weapons {
    pub ready: u32,
    pub total: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Nav,
    Scm,
    Stealth,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Quantum {
    pub state: Travel,
    pub destination: Option<String>,
    /// In seconds.
    pub eta: Option<u32>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Travel {
    Off,
    Idle,
    Aligning,
    Traveling,
    Cooldown,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Player {
    pub health: Option<u8>,
    pub oxygen: Option<u8>,
    pub hunger: Option<u8>,
    pub thirst: Option<u8>,
    pub condition: Option<Condition>,
    pub seat: Option<Seat>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Condition {
    Up,
    Downed,
    Dead,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Seat {
    Pilot,
    Gunner,
    Crew,
}

/// What has to be remembered from one frame of a connection to the next.
#[derive(Default)]
pub struct Observer {
    sequence: u64,
    /// The player went down or died, and what their health was at least since.
    fallen: Option<(Condition, Option<u8>)>,
}

impl Observer {
    /// `None` if the game has sent the same frame again, because it hangs.
    /// `Some(None)` if there is neither a player nor a vehicle.
    pub fn read(&mut self, frame: &Frame) -> Option<Option<Vitals>> {
        let sequence = frame.header.as_ref().map_or(0, |header| header.sequence);
        if sequence != 0 && sequence == self.sequence {
            return None;
        }
        self.sequence = sequence;
        self.hear(frame);
        let state = frame.vehicle.as_ref().and_then(|it| it.state.as_ref());
        let vehicle = state.and_then(|state| vehicle(state, frame.weapons.as_ref()));
        let player = frame.actor.as_ref().map(|actor| self.player(actor));
        let is_there = vehicle.is_some() || player.is_some();
        Some(is_there.then_some(Vitals { vehicle, player }))
    }

    fn hear(&mut self, frame: &Frame) {
        for event in frame.events.iter().flat_map(|events| &events.events) {
            match event.kind {
                2 => self.fallen = Some((Condition::Dead, None)),
                6 => self.fallen = Some((Condition::Downed, None)),
                1 | 5 => self.fallen = None,
                _ => {}
            }
        }
    }

    fn player(&mut self, actor: &ActorFrame) -> Player {
        let vitals = actor.vitals.as_ref();
        let gauge = |of: Option<&Gauge>| of.and_then(part);
        let health = gauge(vitals.and_then(|it| it.health.as_ref()));
        // The game says nothing when somebody was helped up. But the health may
        // still be from before when they went down.
        if let (Some((_, lowest)), Some(health)) = (&mut self.fallen, health) {
            if lowest.is_some_and(|lowest| health > lowest) {
                self.fallen = None;
            } else {
                *lowest = Some(health);
            }
        }
        let condition = match self.fallen {
            Some((condition, _)) => Some(condition),
            // Whether they are down or dead was said before this app listened.
            None => health.filter(|health| *health > 0).map(|_| Condition::Up),
        };
        let role = actor.state.as_ref().map_or(0, |state| state.crew_role);
        Player {
            health,
            oxygen: gauge(vitals.and_then(|it| it.oxygen.as_ref())),
            hunger: gauge(vitals.and_then(|it| it.hunger.as_ref())),
            thirst: gauge(vitals.and_then(|it| it.thirst.as_ref())),
            condition,
            seat: match role {
                1 => Some(Seat::Pilot),
                2 => Some(Seat::Gunner),
                3 => Some(Seat::Crew),
                _ => None,
            },
        }
    }
}

/// From 0 to 100, and 0 only if nothing is left.
fn percent(ratio: f32) -> Option<u8> {
    let percent = ratio.is_finite().then(|| ratio.clamp(0.0, 1.0) * 100.0)?;
    let least = if percent > 0.0 { 1.0 } else { 0.0 };
    Some(percent.round().max(least) as u8)
}

fn part(gauge: &Gauge) -> Option<u8> {
    let has_size = gauge.max.is_finite() && gauge.max > 0.0;
    has_size.then(|| percent(gauge.current / gauge.max))?
}

fn vehicle(state: &VehicleState, weapons: Option<&WeaponsFrame>) -> Option<Vehicle> {
    let class = plain(&state.class_name, TEXT_LIMIT);
    let name = Some(plain(&state.name, TEXT_LIMIT)).filter(|name| !name.is_empty());
    let name = name.unwrap_or_else(|| class.clone());
    if name.is_empty() {
        return None;
    }
    let left = |kind: i32| {
        let pods = weapons.iter().flat_map(|it| &it.countermeasures);
        let pods = pods.filter(|pod| pod.kind == kind).map(|pod| pod.amount);
        let sum = pods.reduce(u32::saturating_add);
        sum.map(|sum| sum.min(COUNT_LIMIT))
    };
    let count = |count: usize| count.min(COUNT_LIMIT as usize) as u32;
    let guns = weapons.map(|it| &it.weapons).filter(|it| !it.is_empty());
    let flight = state.flight.as_ref().and_then(|it| it.state.as_ref());
    Some(Vehicle {
        name,
        class,
        kind: match state.kind {
            1 => Some(Kind::Ship),
            2 => Some(Kind::Ground),
            3 => Some(Kind::Hover),
            4 => Some(Kind::Boat),
            _ => None,
        },
        health: state.health.and_then(percent),
        shields: state.shields.as_ref().map(|shields| Shields {
            level: percent(shields.level),
            // One that isn't known would move the others to another side.
            faces: Some(shields.faces.iter().map(|face| percent(*face)))
                .filter(|faces| matches!(faces.len(), 1 | 2 | 4))
                .and_then(Iterator::collect),
        }),
        warnings: state.annunciators.as_ref().map(|lights| {
            let lights = [
                (lights.missile, Warning::Missile),
                (lights.hit, Warning::Hit),
                (lights.proximity, Warning::Proximity),
                (lights.power, Warning::Power),
                (lights.weapons, Warning::Weapons),
                (lights.thrusters, Warning::Thrusters),
                (lights.shields, Warning::Shields),
                (lights.cooling, Warning::Cooling),
                (lights.quantum, Warning::Quantum),
                (lights.radar, Warning::Radar),
            ];
            // Below that it is fine, switched off or not said.
            let lit = lights.into_iter().filter(|(it, _)| (3..=6).contains(it));
            lit.map(|(_, warning)| warning).collect()
        }),
        decoys: left(1),
        noise: left(2),
        weapons: guns.map(|guns| Weapons {
            ready: count(guns.iter().filter(|gun| gun.ready).count()),
            total: count(guns.len()),
        }),
        landed: flight.map(|flight| flight.is_landed),
        mode: state.master_mode.as_ref().and_then(|it| match it.mode {
            1 => Some(Mode::Nav),
            2 => Some(Mode::Scm),
            3 => Some(Mode::Stealth),
            _ => None,
        }),
        quantum: state.quantum_travel.as_ref().and_then(|it| {
            let destination = it.destination.as_ref();
            let destination = destination.map(|it| plain(&it.display_name, TEXT_LIMIT));
            let eta = it.eta_seconds.filter(|eta| eta.is_finite());
            Some(Quantum {
                state: match it.state {
                    1 => Travel::Off,
                    2 => Travel::Idle,
                    3 => Travel::Aligning,
                    4 => Travel::Traveling,
                    5 => Travel::Cooldown,
                    _ => return None,
                },
                destination: destination.filter(|name| !name.is_empty()),
                eta: eta.map(|eta| eta.clamp(0.0, ETA_LIMIT).round() as u32),
            })
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::*;
    use prost::Message;
    use serde_json::{Value, json};

    /// Written by hand, so a wrong tag or type in the structs fails here.
    fn message(tag: u8, parts: &[Vec<u8>]) -> Vec<u8> {
        let body = parts.concat();
        let length = u8::try_from(body.len()).unwrap();
        let length = if length < 128 {
            vec![length]
        } else {
            vec![length, 1]
        };
        [vec![tag << 3 | 2], length, body].concat()
    }

    fn text(tag: u8, text: &str) -> Vec<u8> {
        message(tag, &[text.into()])
    }

    fn int(tag: u8, value: u8) -> Vec<u8> {
        vec![tag << 3, value]
    }

    fn float(tag: u8, value: f32) -> Vec<u8> {
        [&[tag << 3 | 5], &value.to_le_bytes()[..]].concat()
    }

    fn floats(tag: u8, values: &[f32]) -> Vec<u8> {
        let values = values.iter().map(|value| value.to_le_bytes().to_vec());
        message(tag, &values.collect::<Vec<_>>())
    }

    fn gauge(tag: u8, current: f32, max: f32) -> Vec<u8> {
        message(tag, &[float(1, current), float(2, max)])
    }

    fn read(frame: &Frame) -> Option<Vitals> {
        Observer::default().read(frame).unwrap()
    }

    fn flying(change: impl FnOnce(&mut VehicleState)) -> Value {
        let mut state = VehicleState {
            class_name: "XX_Ship".into(),
            ..VehicleState::default()
        };
        change(&mut state);
        let frame = Frame {
            vehicle: Some(VehicleFrame { state: Some(state) }),
            ..Frame::default()
        };
        json!(read(&frame))["vehicle"].clone()
    }

    #[test]
    fn everything_is_read_from_its_published_field_number() {
        let frame = [
            message(1, &[int(1, 9)]),
            message(
                3,
                &[message(
                    2,
                    &[
                        text(1, "Aegis Hammerhead"),
                        text(2, "AEGS_Hammerhead"),
                        int(4, 1),
                        message(7, &[int(1, 1), int(2, 2), int(9, 6), int(10, 5)]),
                        message(8, &[message(1, &[int(1, 1)])]),
                        message(10, &[float(1, 0.9), floats(2, &[1.0, 0.8, 0.0, 1.0])]),
                        float(11, 0.871),
                        message(12, &[int(1, 2), int(2, 1)]),
                        message(
                            13,
                            &[int(1, 4), message(4, &[text(2, "Daymar")]), float(5, 41.7)],
                        ),
                    ],
                )],
            ),
            message(
                4,
                &[
                    message(4, &[text(1, "Gun"), int(2, 1), int(3, 1)]),
                    message(4, &[int(2, 1)]),
                    message(5, &[int(1, 1), int(2, 30)]),
                    message(5, &[int(1, 1), int(2, 10)]),
                    message(5, &[int(1, 2), int(2, 5)]),
                ],
            ),
            message(
                6,
                &[
                    message(
                        1,
                        &[
                            gauge(1, 50.0, 200.0),
                            gauge(2, 98.0, 100.0),
                            gauge(3, 60.0, 100.0),
                            gauge(4, 55.0, 100.0),
                        ],
                    ),
                    message(2, &[int(1, 3), int(2, 2), int(4, 7)]),
                ],
            ),
        ]
        .concat();
        // Kept short enough for the lengths above.
        let frame = Frame::decode(&*frame).unwrap();
        assert_eq!(frame.header.as_ref().unwrap().sequence, 9);
        let expected = json!({
            "vehicle": {"name": "Aegis Hammerhead", "class": "AEGS_Hammerhead", "kind": "ship",
                "health": 87, "shields": {"level": 90, "faces": [100, 80, 0, 100]},
                "warnings": ["missile", "hit"], "decoys": 40, "noise": 5,
                "weapons": {"ready": 1, "total": 2}, "landed": true, "mode": "scm",
                "quantum": {"state": "traveling", "destination": "Daymar", "eta": 42}},
            "player": {"health": 25, "oxygen": 98, "hunger": 60, "thirst": 55,
                "condition": "up", "seat": "gunner"}
        });
        assert_eq!(json!(read(&frame)), expected);
        // The party's come in the same form.
        assert_eq!(
            serde_json::from_value::<Vitals>(expected).ok(),
            read(&frame)
        );
        // Told once: a game that hangs sends the same frame again.
        let mut reader = Observer::default();
        assert!(reader.read(&frame).is_some());
        assert_eq!(reader.read(&frame), None);
    }

    #[test]
    fn what_the_game_does_not_say_is_not_zero() {
        let bare = flying(|_| {});
        let expected = json!({"name": "XX_Ship", "class": "XX_Ship", "kind": null, "health": null,
            "shields": null, "warnings": null, "decoys": null, "noise": null, "weapons": null,
            "landed": null, "mode": null, "quantum": null});
        assert_eq!(bare, expected);
        let nobody = flying(|state| state.class_name = "\u{202e} ".into());
        assert_eq!(nobody, Value::Null);
        assert_eq!(read(&Frame::default()), None);
        let frame = Frame {
            actor: Some(ActorFrame::default()),
            weapons: Some(WeaponsFrame::default()),
            ..Frame::default()
        };
        let expected = json!({"vehicle": null, "player": {"health": null, "oxygen": null,
            "hunger": null, "thirst": null, "condition": null, "seat": null}});
        assert_eq!(json!(read(&frame)), expected);
    }

    #[test]
    fn a_number_that_is_none_is_not_known_and_the_others_have_limits() {
        for (ratio, expected) in [
            (0.0, json!(0)),
            (-0.5, json!(0)),
            // Something is left.
            (0.0001, json!(1)),
            (0.505, json!(51)),
            (1.0, json!(100)),
            (7.5, json!(100)),
            (f32::NAN, json!(null)),
            (f32::INFINITY, json!(null)),
            (f32::NEG_INFINITY, json!(null)),
        ] {
            let vehicle = flying(|state| {
                state.health = Some(ratio);
                state.shields = Some(VehicleShields {
                    level: ratio,
                    faces: vec![1.0, ratio],
                });
            });
            assert_eq!(vehicle["health"], expected, "{ratio}");
            assert_eq!(vehicle["shields"]["level"], expected, "{ratio}");
            let faces = if expected.is_null() {
                Value::Null
            } else {
                json!([100, expected])
            };
            assert_eq!(vehicle["shields"]["faces"], faces, "{ratio}");
        }
        for (current, max, expected) in [
            (30.0, 120.0, Some(25)),
            (30.0, 0.0, None),
            (30.0, -1.0, None),
            (30.0, f32::NAN, None),
            (30.0, f32::INFINITY, None),
            (f32::NAN, 100.0, None),
            (f32::INFINITY, f32::INFINITY, None),
            (300.0, 100.0, Some(100)),
        ] {
            assert_eq!(part(&Gauge { current, max }), expected, "{current}/{max}");
        }
        for count in [0, 3, 5, 200] {
            let shields = VehicleShields {
                level: 1.0,
                faces: vec![1.0; count],
            };
            let vehicle = flying(|state| state.shields = Some(shields));
            assert_eq!(vehicle["shields"], json!({"level": 100, "faces": null}));
        }
        for (eta, expected) in [
            (0.2, json!(0)),
            (-3.0, json!(0)),
            (1e30, json!(86_400)),
            (f32::NAN, json!(null)),
        ] {
            let vehicle = flying(|state| {
                state.quantum_travel = Some(QuantumTravel {
                    state: 3,
                    destination: None,
                    eta_seconds: Some(eta),
                });
            });
            let expected = json!({"state": "aligning", "destination": null, "eta": expected});
            assert_eq!(vehicle["quantum"], expected);
        }
        let pod = Countermeasures {
            kind: 1,
            amount: u32::MAX,
        };
        let weapons = WeaponsFrame {
            weapons: vec![WeaponState { ready: true }; 20_000],
            countermeasures: vec![pod.clone(), pod],
        };
        let state = VehicleState {
            name: "x\u{7}".repeat(500),
            ..VehicleState::default()
        };
        let ship = vehicle(&state, Some(&weapons)).unwrap();
        assert_eq!((ship.decoys, ship.noise), (Some(9_999), None));
        assert_eq!(ship.weapons.unwrap().total, 9_999);
        assert_eq!(ship.name, "x".repeat(TEXT_LIMIT));
    }

    #[test]
    fn only_lights_that_show_a_problem_are_warnings() {
        for (light, is_on) in [(0, false), (1, false), (2, false), (3, true), (4, true)]
            .into_iter()
            .chain([(5, true), (6, true), (7, false), (-1, false)])
        {
            let vehicle = flying(|state| {
                state.annunciators = Some(Annunciators {
                    radar: light,
                    ..Annunciators::default()
                });
            });
            let expected = if is_on { json!(["radar"]) } else { json!([]) };
            assert_eq!(vehicle["warnings"], expected, "{light}");
        }
        let vehicle = flying(|state| {
            state.annunciators = Some(Annunciators {
                power: 3,
                weapons: 3,
                thrusters: 3,
                shields: 3,
                cooling: 3,
                quantum: 3,
                radar: 3,
                proximity: 3,
                hit: 3,
                missile: 3,
            });
        });
        let all = json!([
            "missile",
            "hit",
            "proximity",
            "power",
            "weapons",
            "thrusters",
            "shields",
            "cooling",
            "quantum",
            "radar"
        ]);
        assert_eq!(vehicle["warnings"], all);
    }

    #[test]
    fn what_a_server_says_of_others_is_checked() {
        let checked = |vitals: Value| {
            let vitals = serde_json::from_value::<Vitals>(vitals).unwrap();
            vitals.checked().map(|vitals| json!(vitals))
        };
        let ship = |name: &str, rest: Value| {
            let mut ship = json!({"name": name, "class": "XX_Ship"});
            let rest = rest.as_object().unwrap().clone();
            ship.as_object_mut().unwrap().extend(rest);
            json!({"vehicle": ship})
        };
        let quantum = |destination: &str, eta: u32| json!({"quantum": {"state": "aligning", "destination": destination, "eta": eta}});
        let long = "x".repeat(200);
        let cleaned = checked(ship(&format!("\u{202e}{long}"), quantum(&long, 90))).unwrap();
        assert_eq!(cleaned["vehicle"]["name"], long[..80]);
        assert_eq!(cleaned["vehicle"]["quantum"]["destination"], long[..80]);
        assert_eq!(cleaned["vehicle"]["quantum"]["eta"], 90);
        let odd = checked(ship("Ship", quantum("\u{7}", 90_000))).unwrap();
        let expected = json!({"state": "aligning", "destination": null, "eta": null});
        assert_eq!(odd["vehicle"]["quantum"], expected);
        for wrong in [
            ship("\u{202e}", json!({})),
            ship("Ship", json!({"health": 101})),
            ship("Ship", json!({"shields": {"level": 101}})),
            ship("Ship", json!({"shields": {"faces": [1, 2, 3]}})),
            ship("Ship", json!({"shields": {"faces": [1, 101]}})),
            ship("Ship", json!({"warnings": vec!["hit"; 11]})),
            ship("Ship", json!({"decoys": 10_000})),
            ship("Ship", json!({"noise": 10_000})),
            ship("Ship", json!({"weapons": {"ready": 10_000, "total": 1}})),
            ship("Ship", json!({"weapons": {"ready": 1, "total": 10_000}})),
            json!({"player": {"health": 101}}),
            json!({"player": {"oxygen": 101}}),
            json!({"player": {"hunger": 101}}),
            json!({"player": {"thirst": 101}}),
        ] {
            assert_eq!(checked(wrong.clone()), None, "{wrong}");
        }
        let all = ship(
            "Ship",
            json!({"health": 100, "shields": {"level": 0, "faces": [100]}}),
        );
        assert!(checked(all).is_some());
    }

    const DEAD: i32 = 2;
    const RESPAWN: i32 = 5;
    const DOWNED: i32 = 6;

    #[test]
    fn whoever_went_down_is_down_until_the_game_or_their_health_says_otherwise() {
        use Condition::{Dead, Downed, Up};
        let run = |frames: &[(&[i32], f32, Option<Condition>)]| {
            let mut reader = Observer::default();
            for (at, (events, health, expected)) in frames.iter().enumerate() {
                let events = events.iter().map(|&kind| GameEvent { kind });
                let gauge = Gauge {
                    current: *health,
                    max: 100.0,
                };
                let frame = Frame {
                    events: Some(EventsFrame {
                        events: events.collect(),
                    }),
                    actor: Some(ActorFrame {
                        vitals: Some(ActorVitals {
                            health: Some(gauge),
                            ..ActorVitals::default()
                        }),
                        state: None,
                    }),
                    ..Frame::default()
                };
                let player = reader.read(&frame).unwrap().unwrap().player.unwrap();
                assert_eq!(player.condition, *expected, "{at} of {frames:?}");
            }
        };
        // The health can be a moment late, and somebody can be helped up.
        run(&[
            (&[], 80.0, Some(Up)),
            (&[DOWNED], 80.0, Some(Downed)),
            (&[], 0.0, Some(Downed)),
            (&[], 0.0, Some(Downed)),
            (&[], 20.0, Some(Up)),
        ]);
        // They bleed out, and are back somewhere else.
        run(&[
            (&[DOWNED], 10.0, Some(Downed)),
            (&[], 5.0, Some(Downed)),
            (&[DEAD], 0.0, Some(Dead)),
            (&[], 0.0, Some(Dead)),
            (&[RESPAWN], 0.0, None),
            (&[], 100.0, Some(Up)),
        ]);
        run(&[(&[1], 100.0, Some(Up)), (&[DEAD], f32::NAN, Some(Dead))]);
        run(&[(&[DEAD, RESPAWN], 100.0, Some(Up))]);
        run(&[(&[RESPAWN, DEAD, 3, 99], 100.0, Some(Dead))]);
        // Whatever happened before this app listened isn't known.
        run(&[(&[], 0.0, None), (&[], 3.0, Some(Up))]);
    }
}
