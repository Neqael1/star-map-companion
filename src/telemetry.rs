//! Read-only access to the local Star Citizen telemetry service.

use http_body_util::BodyExt;
use hyper::{Request, body::Bytes};
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use prost::Message;
use serde::Serialize;
use tokio::sync::mpsc;

/// Whether anything that the game says may be sent to a community server, or taken
/// from one. While this is off, no setting and no server can change that.
pub const SHARED_TELEMETRY: bool = cfg!(feature = "shared-telemetry");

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

/// Passes on every frame that the game sends, until that ends. Returns why it did.
/// How long to wait for the next one is up to the caller.
///
/// The passphrase is trimmed and validated before it is sent. It is never included in errors.
pub async fn stream(passphrase: &str, frames: mpsc::Sender<Frame>) -> String {
    match read_stream(passphrase, frames).await {
        Ok(()) => "Star Citizen telemetry ended.".into(),
        Err(error) => error,
    }
}

async fn read_stream(passphrase: &str, frames: mpsc::Sender<Frame>) -> Result<(), String> {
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
    read_from(port, passphrase, frames).await
}

async fn read_from(port: u16, passphrase: &str, frames: mpsc::Sender<Frame>) -> Result<(), String> {
    let endpoint = format!("127.0.0.1:{port}");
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
    while let Some(frame) = response.body_mut().frame().await {
        let frame = frame.map_err(|_| "Could not read Star Citizen telemetry.".to_owned())?;
        if let Some(chunk) = frame.data_ref() {
            data.extend_from_slice(chunk);
            while let Some((payload, consumed)) = grpc_payload(&data)? {
                let telemetry = Frame::decode(payload)
                    .map_err(|_| "Star Citizen sent an invalid telemetry frame.".to_owned())?;
                data.drain(..consumed);
                if frames.send(telemetry).await.is_err() {
                    return Ok(());
                }
            }
        } else if let Some(trailers) = frame.trailers_ref() {
            check_grpc_status(trailers)?;
        }
    }
    if data.is_empty() {
        Ok(())
    } else {
        Err("Star Citizen telemetry ended partway through a frame.".into())
    }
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

/// What the game says only when it changes, for as long as one connection lasts.
#[derive(Default)]
pub struct Reader {
    location: Vec<String>,
    /// The last tracked contract that it has described, and in which revision.
    contract: Option<(u32, ContractDetails)>,
}

impl Reader {
    /// To be done with every frame. Takes what is to be kept out of it.
    pub fn note(&mut self, frame: &mut Frame) {
        let Some(actor) = &mut frame.actor else {
            // Whoever comes next may be somewhere else.
            self.location.clear();
            return;
        };
        let Some(state) = &mut actor.state else {
            return;
        };
        if let Some(location) = state.location.take() {
            let names = location.hierarchy.into_iter();
            self.location = names.map(|part| part.display_name).collect();
        }
        if let Some(contract) = &mut state.tracked_contract
            && let Some(details) = contract.details.take()
        {
            self.contract = Some((contract.revision, details));
        }
    }

    /// `None` if this frame, with what was noted, doesn't have all of it.
    pub fn snapshot(&self, frame: &Frame) -> Option<Snapshot> {
        let state = frame.actor.as_ref()?.state.as_ref()?;
        let vehicle = frame.vehicle.as_ref().and_then(|it| it.state.as_ref());
        let vehicle = vehicle.filter(|it| !(it.name.is_empty() && it.class_name.is_empty()));
        let snapshot = Snapshot {
            location: self.location.clone(),
            vehicle: vehicle.map(|state| Vehicle {
                name: state.name.clone(),
                class_name: state.class_name.clone(),
            }),
            balance: (state.uec_balance != 0).then_some(state.uec_balance),
            ..Snapshot::default()
        };
        let Some(tracked) = &state.tracked_contract else {
            return Some(snapshot);
        };
        let known = self.contract.as_ref();
        let (_, contract) = known.filter(|(revision, _)| *revision == tracked.revision)?;
        let objective = contract.current_objective.as_ref();
        Some(Snapshot {
            contract_id: nonempty(&contract.contract_id),
            title: nonempty(&contract.title),
            giver: nonempty(&contract.giver_name),
            objective: objective.map(|objective| objective.text.clone()),
            completed: Some(contract.objectives_completed),
            total: Some(contract.objectives_total),
            ends_at: contract.ends_at_unix_ms,
            ..snapshot
        })
    }
}

fn nonempty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

// Read-only subset of the published sc.game.telemetry.v1 wire schema.
// https://developers.robertsspaceindustries.com/sc/sdk/5.0.0/api/sc-game-telemetry-v1/
#[derive(Clone, PartialEq, Message)]
pub struct Frame {
    #[prost(message, optional, tag = "1")]
    pub header: Option<FrameHeader>,
    #[prost(message, optional, tag = "3")]
    pub vehicle: Option<VehicleFrame>,
    #[prost(message, optional, tag = "4")]
    pub weapons: Option<WeaponsFrame>,
    #[prost(message, optional, tag = "5")]
    pub events: Option<EventsFrame>,
    #[prost(message, optional, tag = "6")]
    pub actor: Option<ActorFrame>,
}

#[derive(Clone, PartialEq, Message)]
pub struct FrameHeader {
    /// Another one in each frame, unless the game hangs.
    #[prost(uint64, tag = "1")]
    pub sequence: u64,
}

#[derive(Clone, PartialEq, Message)]
pub struct VehicleFrame {
    #[prost(message, optional, tag = "2")]
    pub state: Option<VehicleState>,
}

#[derive(Clone, PartialEq, Message)]
pub struct VehicleState {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub class_name: String,
    #[prost(int32, tag = "4")]
    pub kind: i32,
    #[prost(message, optional, tag = "7")]
    pub annunciators: Option<Annunciators>,
    #[prost(message, optional, tag = "8")]
    pub flight: Option<VehicleFlight>,
    #[prost(message, optional, tag = "10")]
    pub shields: Option<VehicleShields>,
    #[prost(float, optional, tag = "11")]
    pub health: Option<f32>,
    #[prost(message, optional, tag = "12")]
    pub master_mode: Option<MasterMode>,
    #[prost(message, optional, tag = "13")]
    pub quantum_travel: Option<QuantumTravel>,
}

/// The lights of the warning panel: 1 for fine, 2 for off, from 3 on a problem.
#[derive(Clone, PartialEq, Message)]
pub struct Annunciators {
    #[prost(int32, tag = "1")]
    pub power: i32,
    #[prost(int32, tag = "2")]
    pub weapons: i32,
    #[prost(int32, tag = "3")]
    pub thrusters: i32,
    #[prost(int32, tag = "4")]
    pub shields: i32,
    #[prost(int32, tag = "5")]
    pub cooling: i32,
    #[prost(int32, tag = "6")]
    pub quantum: i32,
    #[prost(int32, tag = "7")]
    pub radar: i32,
    #[prost(int32, tag = "8")]
    pub proximity: i32,
    #[prost(int32, tag = "9")]
    pub hit: i32,
    #[prost(int32, tag = "10")]
    pub missile: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct VehicleFlight {
    #[prost(message, optional, tag = "1")]
    pub state: Option<FlightState>,
}

#[derive(Clone, PartialEq, Message)]
pub struct FlightState {
    #[prost(bool, tag = "1")]
    pub is_landed: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct VehicleShields {
    #[prost(float, tag = "1")]
    pub level: f32,
    #[prost(float, repeated, tag = "2")]
    pub faces: Vec<f32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MasterMode {
    #[prost(int32, tag = "1")]
    pub mode: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct QuantumTravel {
    #[prost(int32, tag = "1")]
    pub state: i32,
    #[prost(message, optional, tag = "4")]
    pub destination: Option<LocationName>,
    #[prost(float, optional, tag = "5")]
    pub eta_seconds: Option<f32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct WeaponsFrame {
    #[prost(message, repeated, tag = "4")]
    pub weapons: Vec<WeaponState>,
    #[prost(message, repeated, tag = "5")]
    pub countermeasures: Vec<Countermeasures>,
}

#[derive(Clone, PartialEq, Message)]
pub struct WeaponState {
    #[prost(bool, tag = "3")]
    pub ready: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct Countermeasures {
    /// 1 for decoys, 2 for noise.
    #[prost(int32, tag = "1")]
    pub kind: i32,
    #[prost(uint32, tag = "2")]
    pub amount: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct EventsFrame {
    #[prost(message, repeated, tag = "1")]
    pub events: Vec<GameEvent>,
}

#[derive(Clone, PartialEq, Message)]
pub struct GameEvent {
    /// 1 for a player who has come into the world, 2 dead, 5 back again, 6 downed.
    #[prost(int32, tag = "1")]
    pub kind: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ActorFrame {
    #[prost(message, optional, tag = "1")]
    pub vitals: Option<ActorVitals>,
    #[prost(message, optional, tag = "2")]
    pub state: Option<ActorState>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ActorVitals {
    #[prost(message, optional, tag = "1")]
    pub health: Option<Gauge>,
    #[prost(message, optional, tag = "2")]
    pub oxygen: Option<Gauge>,
    #[prost(message, optional, tag = "3")]
    pub hunger: Option<Gauge>,
    #[prost(message, optional, tag = "4")]
    pub thirst: Option<Gauge>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Gauge {
    #[prost(float, tag = "1")]
    pub current: f32,
    #[prost(float, tag = "2")]
    pub max: f32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ActorState {
    /// 1 for a pilot, 2 for a gunner, 3 for the rest of a crew.
    #[prost(int32, tag = "2")]
    pub crew_role: i32,
    #[prost(int64, tag = "4")]
    pub uec_balance: i64,
    #[prost(message, optional, tag = "6")]
    pub location: Option<ActorLocation>,
    #[prost(message, optional, tag = "7")]
    pub tracked_contract: Option<ActorContract>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ActorLocation {
    #[prost(message, repeated, tag = "1")]
    pub hierarchy: Vec<LocationName>,
}

#[derive(Clone, PartialEq, Message)]
pub struct LocationName {
    #[prost(string, tag = "2")]
    pub display_name: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct ActorContract {
    #[prost(uint32, tag = "1")]
    pub revision: u32,
    /// Sent once for each revision.
    #[prost(message, optional, tag = "2")]
    pub details: Option<ContractDetails>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ContractDetails {
    #[prost(string, tag = "1")]
    pub contract_id: String,
    #[prost(string, tag = "2")]
    pub title: String,
    #[prost(string, tag = "3")]
    pub giver_name: String,
    #[prost(message, optional, tag = "4")]
    pub current_objective: Option<ContractObjective>,
    #[prost(uint32, tag = "5")]
    pub objectives_completed: u32,
    #[prost(uint32, tag = "6")]
    pub objectives_total: u32,
    #[prost(int64, optional, tag = "7")]
    pub ends_at_unix_ms: Option<i64>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ContractObjective {
    #[prost(string, tag = "1")]
    pub text: String,
}

#[cfg(test)]
pub mod game;

#[cfg(test)]
mod tests {
    use super::{
        game::{Game, framed},
        *,
    };
    use tokio::task::JoinHandle;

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

    fn in_game(state: ActorState) -> Frame {
        Frame {
            actor: Some(ActorFrame {
                state: Some(state),
                vitals: None,
            }),
            ..Frame::default()
        }
    }

    fn at(names: &[&str]) -> Option<ActorLocation> {
        let names = names.iter().map(|name| LocationName {
            display_name: (*name).into(),
        });
        Some(ActorLocation {
            hierarchy: names.collect(),
        })
    }

    fn tracking(revision: u32, details: Option<ContractDetails>) -> Option<ActorContract> {
        Some(ActorContract { revision, details })
    }

    fn titled(title: &str) -> Option<ContractDetails> {
        Some(ContractDetails {
            title: title.into(),
            ..ContractDetails::default()
        })
    }

    impl Reader {
        fn read(&mut self, mut frame: Frame) -> Option<Snapshot> {
            self.note(&mut frame);
            self.snapshot(&frame)
        }
    }

    #[test]
    fn telemetry_frame_maps_location_and_contract_fields() {
        let details = ContractDetails {
            contract_id: "contract-id".into(),
            title: "Delivery Run".into(),
            giver_name: "Dispatcher".into(),
            current_objective: Some(ContractObjective {
                text: "Deliver 1/2 boxes".into(),
            }),
            objectives_completed: 1,
            objectives_total: 2,
            ends_at_unix_ms: Some(1234),
        };
        let frame = in_game(ActorState {
            location: at(&["Stanton"]),
            tracked_contract: tracking(1, Some(details)),
            ..ActorState::default()
        });
        let snapshot = Reader::default().read(frame).unwrap();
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
            let frame = Frame::decode(payload).unwrap();
            Reader::default().read(frame).unwrap()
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
        let mut reader = Reader::default();
        let mut read = |tracked_contract| {
            let snapshot = reader.read(in_game(ActorState {
                tracked_contract,
                ..ActorState::default()
            }));
            snapshot.map(|it| it.title)
        };
        assert_eq!(read(tracking(3, None)), None);
        // The game says each revision once.
        assert_eq!(read(tracking(3, titled("A"))), Some(Some("A".into())));
        assert_eq!(read(tracking(3, None)), Some(Some("A".into())));
        // What it said of the last one says nothing about this one.
        assert_eq!(read(tracking(4, None)), None);
        assert_eq!(read(tracking(4, titled("B"))), Some(Some("B".into())));
        // Tracked again after a while, it isn't said again.
        assert_eq!(read(None), Some(None));
        assert_eq!(read(tracking(4, None)), Some(Some("B".into())));
    }

    #[test]
    fn a_location_stands_until_there_is_another_or_no_player() {
        let mut reader = Reader::default();
        let mut read = |location| {
            let snapshot = reader.read(in_game(ActorState {
                location,
                ..ActorState::default()
            }));
            snapshot.unwrap().location
        };
        assert_eq!(read(at(&["Stanton", "Hurston"])), ["Stanton", "Hurston"]);
        assert_eq!(read(None), ["Stanton", "Hurston"]);
        // Said to be unknown.
        assert_eq!(read(at(&[])), [""; 0]);
        read(at(&["Stanton"]));
        assert_eq!(reader.read(Frame::default()), None);
        let snapshot = reader.read(in_game(ActorState::default()));
        assert_eq!(snapshot, Some(Snapshot::default()));
    }

    /// Reads from this game until the end of it.
    fn reading(
        game: &Game,
        passphrase: &'static str,
    ) -> (JoinHandle<Result<(), String>>, mpsc::Receiver<Frame>) {
        let (sender, frames) = mpsc::channel(2);
        let port = game.port;
        let reading = async move { read_from(port, passphrase, sender).await };
        (tokio::spawn(reading), frames)
    }

    fn numbered(sequence: u64) -> Frame {
        Frame {
            header: Some(FrameHeader { sequence }),
            ..Frame::default()
        }
    }

    #[tokio::test]
    async fn every_frame_is_read_however_it_is_cut() {
        let game = Game::start().await;
        let (reading, mut frames) = reading(&game, "open sesame");
        game.until(1).await;
        let bytes = |sequence| framed(&numbered(sequence).encode_to_vec());
        for number in 1..=20 {
            game.say(&numbered(number));
        }
        let two = [bytes(21), bytes(22), bytes(23)].concat();
        let (start, end) = two.split_at(two.len() - 3);
        game.send(start);
        for number in 1..=22 {
            assert_eq!(frames.recv().await, Some(numbered(number)));
        }
        game.send(end);
        assert_eq!(frames.recv().await, Some(numbered(23)));
        assert!(frames.try_recv().is_err());
        game.end(Some("0"));
        assert_eq!(reading.await.unwrap(), Ok(()));
        assert_eq!(game.opened(), 1);
    }

    #[tokio::test]
    async fn whoever_stops_reading_leaves_no_connection_behind() {
        let game = Game::start().await;
        let (reading, frames) = reading(&game, "open sesame");
        game.until(1).await;
        reading.abort();
        drop(frames);
        game.until(0).await;
    }

    #[tokio::test]
    async fn what_goes_wrong_is_told_apart() {
        let game = Game::start().await;
        let (wrong, _frames) = reading(&game, "secret words");
        let error = wrong.await.unwrap().unwrap_err();
        assert!(error.contains("rejected the passphrase"), "{error}");
        for (refusal, expected) in [
            ((200, "14"), "is unavailable"),
            ((200, "8"), "rate limited"),
            ((200, "13"), "service error"),
            ((403, "0"), "HTTP status 403"),
        ] {
            game.refuse(Some(refusal));
            let (reading, _frames) = reading(&game, "open sesame");
            let error = reading.await.unwrap().unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        game.refuse(None);
        assert_eq!(game.opened(), 0);

        type End = fn(&Game);
        let ends: [(End, &str); 7] = [
            // The player has made a new passphrase.
            (|game| game.end(Some("16")), "rejected the passphrase"),
            (|game| game.end(Some("14")), "is unavailable"),
            (Game::crash, "Could not read"),
            (|game| game.send(&framed(&[0xff; 9])), "invalid telemetry"),
            (|game| game.send(&[1, 0, 0, 0, 0]), "compressed"),
            (|game| game.send(&[0, 0, 16, 0, 1]), "1 MiB limit"),
            (
                |game| {
                    game.send(&[0, 0, 0, 0, 9, 1]);
                    game.end(None);
                },
                "partway through a frame",
            ),
        ];
        for (end, expected) in ends {
            let (reading, mut frames) = reading(&game, "open sesame");
            game.until(1).await;
            game.say(&numbered(1));
            assert_eq!(frames.recv().await, Some(numbered(1)));
            end(&game);
            let error = reading.await.unwrap().unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("sesame"));
            game.end(None);
            game.until(0).await;
        }
        let mut nobody = Game::start().await;
        nobody.port = 1;
        let (reading, _frames) = reading(&nobody, "open sesame");
        let error = reading.await.unwrap().unwrap_err();
        assert_eq!(
            error,
            "Could not connect to Star Citizen telemetry at 127.0.0.1:1."
        );
    }
}
