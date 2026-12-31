//! Read-only access to the local Star Citizen telemetry service.

use std::time::Duration;

use http_body_util::BodyExt;
use hyper::{Request, body::Bytes};
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use prost::Message;
use serde::Serialize;

/// Whether anything that the game says may be sent to a community server, or taken
/// from one. While this is off, no setting and no server can change that.
pub const SHARED_TELEMETRY: bool = cfg!(feature = "shared-telemetry");

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_GRPC_FRAME_BYTES: usize = 1024 * 1024;
const TELEMETRY_METHOD: &str = "/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream";

/// The player location, ship, money and tracked contract available in one telemetry frame.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub location: Vec<String>,
    pub contract_id: Option<String>,
    pub title: Option<String>,
    pub giver: Option<String>,
    pub objective: Option<String>,
    pub completed: Option<u32>,
    pub total: Option<u32>,
    pub ends_at: Option<i64>,
    /// What the player is controlling now, if anything.
    pub vehicle: Option<Vehicle>,
    /// The player's UEC. The game sends 0 both for no money and for not known, so 0 is not reported.
    pub balance: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Vehicle {
    pub name: String,
    pub class_name: String,
}

/// Reads the first complete player snapshot from the game's local telemetry stream.
///
/// The passphrase is trimmed and validated before it is sent. It is never included in errors.
pub async fn read_snapshot(passphrase: &str) -> Result<Snapshot, String> {
    let passphrase = passphrase.trim();
    if passphrase.is_empty() {
        return Err("Enter the Game Telemetry passphrase from Star Citizen options.".to_owned());
    }
    if passphrase.len() > 128 || !passphrase.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(
            "The telemetry passphrase must be at most 128 printable ASCII characters.".to_owned(),
        );
    }
    let port = std::env::var("STAR_MAP_TELEMETRY_PORT")
        .ok()
        .map(|port| port.parse::<u16>())
        .transpose()
        .map_err(|_| "STAR_MAP_TELEMETRY_PORT must be a valid TCP port.".to_owned())?
        .unwrap_or(2942);
    let endpoint = format!("127.0.0.1:{port}");

    tokio::time::timeout(SNAPSHOT_TIMEOUT, async move {
        let connector = hyper_util::client::legacy::connect::HttpConnector::new();
        let client: Client<_, http_body_util::Full<Bytes>> = Client::builder(TokioExecutor::new())
            .http2_only(true)
            .build(connector);
        let request = Request::post(format!("http://{endpoint}{TELEMETRY_METHOD}"))
            .header(hyper::header::CONTENT_TYPE, "application/grpc")
            .header("te", "trailers")
            .header("authorization", format!("Bearer {passphrase}"))
            .body(http_body_util::Full::new(Bytes::from_static(&[
                0, 0, 0, 0, 0,
            ])))
            .map_err(|_| "Could not prepare the telemetry request.".to_owned())?;
        let mut response = client
            .request(request)
            .await
            .map_err(|_| format!("Could not connect to Star Citizen telemetry at {endpoint}."))?;
        if !response.status().is_success() {
            return Err(format!(
                "Star Citizen telemetry returned HTTP status {}.",
                response.status()
            ));
        }
        check_grpc_status(response.headers())?;
        if !response
            .headers()
            .get(hyper::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("application/grpc"))
        {
            return Err("The local telemetry endpoint did not return a gRPC response.".into());
        }

        let mut data = Vec::new();
        let mut latest_location = Vec::new();
        while let Some(frame) = response.body_mut().frame().await {
            let frame = frame.map_err(|_| "Could not read Star Citizen telemetry.".to_owned())?;
            if let Some(chunk) = frame.data_ref() {
                data.extend_from_slice(chunk);
                while let Some((payload, consumed)) = grpc_payload(&data)? {
                    let telemetry = TelemetryFrame::decode(payload)
                        .map_err(|_| "Star Citizen sent an invalid telemetry frame.".to_owned())?;
                    data.drain(..consumed);
                    if let Some(snapshot) = snapshot_from_frame(telemetry, &mut latest_location)? {
                        return Ok(snapshot);
                    }
                }
            } else if let Some(trailers) = frame.trailers_ref() {
                check_grpc_status(trailers)?;
            }
        }
        if data.is_empty() {
            Err("Star Citizen telemetry closed before sending a complete player snapshot.".into())
        } else {
            Err("Star Citizen telemetry ended partway through a frame.".into())
        }
    })
    .await
    .map_err(|_| "Timed out waiting for Star Citizen telemetry.".to_owned())?
}

fn check_grpc_status(headers: &hyper::HeaderMap) -> Result<(), String> {
    match headers.get("grpc-status").map(|value| value.as_bytes()) {
        None | Some(b"0") => Ok(()),
        Some(b"16") => {
            Err("Star Citizen rejected the passphrase. Copy it again from the game options.".into())
        }
        Some(b"14") => Err(
            "Star Citizen telemetry is unavailable. Check that the service is enabled in game."
                .into(),
        ),
        Some(b"8") => {
            Err("Star Citizen telemetry is rate limited. Wait briefly before trying again.".into())
        }
        Some(_) => Err("Star Citizen returned a telemetry service error.".into()),
    }
}

fn grpc_payload(data: &[u8]) -> Result<Option<(&[u8], usize)>, String> {
    if data.len() < 5 {
        return Ok(None);
    }
    if data[0] != 0 {
        return Err("Star Citizen sent a compressed telemetry frame that is not supported.".into());
    }
    let length = u32::from_be_bytes([data[1], data[2], data[3], data[4]]) as usize;
    if length > MAX_GRPC_FRAME_BYTES {
        return Err("Star Citizen telemetry frame exceeded the 1 MiB limit.".to_owned());
    }
    if data.len() < length + 5 {
        return Ok(None);
    }
    Ok(Some((&data[5..5 + length], length + 5)))
}

fn snapshot_from_frame(
    frame: TelemetryFrame,
    latest_location: &mut Vec<String>,
) -> Result<Option<Snapshot>, String> {
    let vehicle = frame
        .vehicle
        .and_then(|vehicle| vehicle.state)
        .filter(|state| !(state.name.is_empty() && state.class_name.is_empty()))
        .map(|state| Vehicle {
            name: state.name,
            class_name: state.class_name,
        });
    let Some(actor) = frame.actor else {
        return Ok(None);
    };
    let Some(state) = actor.state else {
        return Ok(None);
    };
    if let Some(location) = state.location {
        *latest_location = location
            .hierarchy
            .into_iter()
            .map(|part| part.display_name)
            .collect();
    }
    let balance = (state.uec_balance != 0).then_some(state.uec_balance);
    match state.tracked_contract {
        None => Ok(Some(Snapshot {
            location: latest_location.clone(),
            vehicle,
            balance,
            ..Snapshot::default()
        })),
        Some(contract) => {
            let Some(contract) = contract.details else {
                return Ok(None);
            };
            Ok(Some(Snapshot {
                location: latest_location.clone(),
                contract_id: nonempty(contract.contract_id),
                title: nonempty(contract.title),
                giver: nonempty(contract.giver_name),
                objective: contract.current_objective.map(|objective| objective.text),
                completed: Some(contract.objectives_completed),
                total: Some(contract.objectives_total),
                ends_at: contract.ends_at_unix_ms,
                vehicle,
                balance,
            }))
        }
    }
}

fn nonempty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

// Read-only subset of the published sc.game.telemetry.v1 wire schema.
// https://developers.robertsspaceindustries.com/sc/sdk/5.0.0/api/sc-game-telemetry-v1/
#[derive(Clone, PartialEq, Message)]
struct TelemetryFrame {
    #[prost(message, optional, tag = "3")]
    vehicle: Option<VehicleFrame>,
    #[prost(message, optional, tag = "6")]
    actor: Option<ActorFrame>,
}

#[derive(Clone, PartialEq, Message)]
struct VehicleFrame {
    #[prost(message, optional, tag = "2")]
    state: Option<VehicleState>,
}

#[derive(Clone, PartialEq, Message)]
struct VehicleState {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(string, tag = "2")]
    class_name: String,
}

#[derive(Clone, PartialEq, Message)]
struct ActorFrame {
    #[prost(message, optional, tag = "2")]
    state: Option<ActorState>,
}

#[derive(Clone, PartialEq, Message)]
struct ActorState {
    #[prost(int64, tag = "4")]
    uec_balance: i64,
    #[prost(message, optional, tag = "6")]
    location: Option<ActorLocation>,
    #[prost(message, optional, tag = "7")]
    tracked_contract: Option<ActorContract>,
}

#[derive(Clone, PartialEq, Message)]
struct ActorLocation {
    #[prost(message, repeated, tag = "1")]
    hierarchy: Vec<LocationName>,
}

#[derive(Clone, PartialEq, Message)]
struct LocationName {
    #[prost(string, tag = "2")]
    display_name: String,
}

#[derive(Clone, PartialEq, Message)]
struct ActorContract {
    #[prost(message, optional, tag = "2")]
    details: Option<ContractDetails>,
}

#[derive(Clone, PartialEq, Message)]
struct ContractDetails {
    #[prost(string, tag = "1")]
    contract_id: String,
    #[prost(string, tag = "2")]
    title: String,
    #[prost(string, tag = "3")]
    giver_name: String,
    #[prost(message, optional, tag = "4")]
    current_objective: Option<ContractObjective>,
    #[prost(uint32, tag = "5")]
    objectives_completed: u32,
    #[prost(uint32, tag = "6")]
    objectives_total: u32,
    #[prost(int64, optional, tag = "7")]
    ends_at_unix_ms: Option<i64>,
}

#[derive(Clone, PartialEq, Message)]
struct ContractObjective {
    #[prost(string, tag = "1")]
    text: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grpc_frame_can_arrive_in_partial_chunks() {
        let payload = [1, 2, 3, 4];
        let mut framed = vec![0, 0, 0, 0, payload.len() as u8];
        framed.extend_from_slice(&payload);
        assert_eq!(grpc_payload(&framed[..3]).unwrap(), None);
        assert_eq!(grpc_payload(&framed[..6]).unwrap(), None);
        assert_eq!(
            grpc_payload(&framed).unwrap(),
            Some((payload.as_slice(), framed.len()))
        );
    }

    #[test]
    fn telemetry_frame_maps_location_and_contract_fields() {
        let frame = TelemetryFrame {
            vehicle: None,
            actor: Some(ActorFrame {
                state: Some(ActorState {
                    uec_balance: 0,
                    location: Some(ActorLocation {
                        hierarchy: vec![LocationName {
                            display_name: "Stanton".into(),
                        }],
                    }),
                    tracked_contract: Some(ActorContract {
                        details: Some(ContractDetails {
                            contract_id: "contract-id".into(),
                            title: "Delivery Run".into(),
                            giver_name: "Dispatcher".into(),
                            current_objective: Some(ContractObjective {
                                text: "Deliver 1/2 boxes".into(),
                            }),
                            objectives_completed: 1,
                            objectives_total: 2,
                            ends_at_unix_ms: Some(1234),
                        }),
                    }),
                }),
            }),
        };
        let snapshot = snapshot_from_frame(frame, &mut Vec::new())
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.location, ["Stanton"]);
        assert_eq!(snapshot.contract_id.as_deref(), Some("contract-id"));
        assert_eq!(snapshot.title.as_deref(), Some("Delivery Run"));
        assert_eq!(snapshot.giver.as_deref(), Some("Dispatcher"));
        assert_eq!(snapshot.objective.as_deref(), Some("Deliver 1/2 boxes"));
        assert_eq!(snapshot.completed, Some(1));
        assert_eq!(snapshot.total, Some(2));
        assert_eq!(snapshot.ends_at, Some(1234));
        assert_eq!((snapshot.vehicle, snapshot.balance), (None, None));
    }

    #[test]
    fn reads_the_ship_and_balance_from_their_published_field_numbers() {
        // Written by hand, so a wrong tag in the structs above fails here.
        let payload = [
            &[0x1a, 0x11, 0x12, 0x0f][..], // vehicle = 3, state = 2
            &[0x0a, 0x04],                 // name = 1
            b"Ship",
            &[0x12, 0x07], // class_name = 2
            b"XX_Ship",
            &[0x32, 0x05, 0x12, 0x03], // actor = 6, state = 2
            &[0x20, 0xac, 0x02],       // uec_balance = 4
        ]
        .concat();
        let read = |payload: &[u8]| {
            let frame = TelemetryFrame::decode(payload).unwrap();
            snapshot_from_frame(frame, &mut Vec::new())
                .unwrap()
                .unwrap()
        };
        let snapshot = read(&payload);
        let vehicle = Vehicle {
            name: "Ship".into(),
            class_name: "XX_Ship".into(),
        };
        assert_eq!(snapshot.vehicle, Some(vehicle));
        assert_eq!(snapshot.balance, Some(300));
        // On foot, without a balance.
        assert_eq!(read(&[0x32, 0x02, 0x12, 0x00]), Snapshot::default());
    }

    #[test]
    fn tracked_contract_without_details_is_pending_not_empty() {
        let frame = TelemetryFrame {
            vehicle: None,
            actor: Some(ActorFrame {
                state: Some(ActorState {
                    tracked_contract: Some(ActorContract { details: None }),
                    ..ActorState::default()
                }),
            }),
        };
        assert!(
            snapshot_from_frame(frame, &mut Vec::new())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn absent_tracked_contract_is_a_complete_empty_snapshot() {
        let frame = TelemetryFrame {
            vehicle: None,
            actor: Some(ActorFrame {
                state: Some(ActorState::default()),
            }),
        };
        let snapshot = snapshot_from_frame(frame, &mut Vec::new())
            .unwrap()
            .unwrap();
        assert_eq!(snapshot, Snapshot::default());
    }
}
