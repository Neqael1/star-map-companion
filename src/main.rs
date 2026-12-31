#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod board;
mod community;
mod feedback;
mod game_log;
mod https;
mod instance;
mod mission;
mod mobile_share;
mod routing;
mod runs;
mod settings;
mod shared_plan;
mod telemetry;
mod telemetry_service;
mod tray;
mod update;
mod vault;
mod vitals;

use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use board::Board;
use feedback::{Feedback, Side};
use mission::{Action, Mission};
use mobile_share::{MobileShare, ShareInvite};
use serde::{Deserialize, Serialize};
use settings::{GameInstallError, GameInstallStatus};
use shared_plan::SharedPlan;
use telemetry_service::{TelemetryService, TelemetryStatus};

#[derive(Serialize, Deserialize)]
struct Location {
    id: String,
    name: String,
    system: String,
    kind: String,
    #[serde(default)]
    aliases: Vec<String>,
    body: Option<String>,
    gate_to: Option<String>,
    x: u16,
    y: u16,
    overview_x: u16,
    overview_y: u16,
}

#[derive(Serialize, Deserialize)]
struct Edge {
    from: String,
    to: String,
    cost: u32,
}

#[derive(Serialize, Deserialize)]
struct Catalog {
    locations: Vec<Location>,
    edges: Vec<Edge>,
    #[serde(skip)]
    freight_markers: Vec<FreightMarkerReference>,
    /// Filled by the first plan, then reused. See [`Catalog::network`].
    #[serde(skip)]
    network: OnceLock<Result<routing::Network, String>>,
}

impl Catalog {
    fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let mut catalog: Self = serde_json::from_str(include_str!("../data/map.json"))?;
        catalog.freight_markers =
            serde_json::from_str(include_str!("../data/freight-markers.json"))?;
        for reference in &catalog.freight_markers {
            catalog.cargo_node(&reference.location)?;
        }
        Ok(catalog)
    }

    fn node(&self, id: &str) -> Result<usize, String> {
        self.locations
            .iter()
            .position(|location| location.id == id)
            .ok_or_else(|| format!("Unknown location: {id}"))
    }

    fn graph_edges(&self) -> Result<Vec<routing::TravelEdge>, String> {
        let mut edges = Vec::with_capacity(self.edges.len() * 2);
        for edge in &self.edges {
            let from = self.node(&edge.from)?;
            let to = self.node(&edge.to)?;
            let origin = &self.locations[from];
            let destination = &self.locations[to];
            let is_jump = origin.system != destination.system;
            if is_jump
                && (origin.kind != "gate"
                    || destination.kind != "gate"
                    || origin.gate_to.as_deref() != Some(destination.system.as_str())
                    || destination.gate_to.as_deref() != Some(origin.system.as_str()))
            {
                return Err(format!(
                    "Invalid jump gate pairing: {} to {}.",
                    origin.name, destination.name
                ));
            }
            edges.extend([
                routing::TravelEdge {
                    from,
                    to,
                    cost: edge.cost,
                    is_jump,
                },
                routing::TravelEdge {
                    from: to,
                    to: from,
                    cost: edge.cost,
                    is_jump,
                },
            ]);
        }
        Ok(edges)
    }

    /// The shortest paths over the whole map, which take most of the time of a
    /// plan. They are computed only once, as a loaded map never changes.
    fn network(&self) -> Result<&routing::Network, String> {
        self.network
            .get_or_init(|| routing::Network::new(self.locations.len(), &self.graph_edges()?))
            .as_ref()
            .map_err(Clone::clone)
    }

    fn cargo_node(&self, id: &str) -> Result<usize, String> {
        let node = self.node(id)?;
        if self.locations[node].kind == "body" {
            return Err(format!(
                "Choose a cargo location on {}.",
                self.locations[node].name
            ));
        }
        Ok(node)
    }

    fn approach_body(&self, path: &[usize]) -> Option<&str> {
        let (origin, destination) = (path.first()?, path.last()?);
        let origin = &self.locations[*origin];
        let destination = &self.locations[*destination];
        if destination.kind != "outpost" {
            return None;
        }
        let body = destination.body.as_deref()?;
        (origin.id != body
            && origin.body.as_deref() != Some(body)
            && path.iter().any(|&node| self.locations[node].id == body))
        .then_some(body)
    }
}

#[derive(Deserialize)]
struct PlanRequest {
    start: String,
    #[serde(default)]
    end_location: Option<String>,
    missions: Vec<Mission>,
    /// SCU the ship can carry. Without it, cargo space is not considered.
    #[serde(default)]
    capacity: Option<u32>,
}

impl PlanRequest {
    /// Start and requested end node.
    fn endpoints(&self, catalog: &Catalog) -> Result<(usize, Option<usize>), String> {
        let start = catalog.node(&self.start)?;
        let end = self
            .end_location
            .as_deref()
            .map(|id| -> Result<usize, String> {
                let node = catalog.node(id)?;
                if catalog.locations[node].kind == "body" {
                    return Err("Choose a station or outpost as the desired end location.".into());
                }
                Ok(node)
            })
            .transpose()?;
        if self.capacity == Some(0) {
            return Err("Choose a ship that can carry at least 1 SCU.".into());
        }
        Ok((start, end))
    }
}

#[derive(Serialize)]
struct Stop<'a> {
    mission: usize,
    action: Action,
    location: &'a str,
    number: usize,
    cost: u32,
    path: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approach: Option<&'a str>,
}

#[derive(Serialize)]
struct Plan<'a> {
    total_cost: u32,
    total_jumps: usize,
    exact: bool,
    stops: Vec<Stop<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<EndStop<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cargo: Option<routing::CargoFit>,
}

#[derive(Serialize)]
struct EndStop<'a> {
    location: &'a str,
    cost: u32,
    path: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approach: Option<&'a str>,
}

fn make_plan(catalog: &Catalog, request: &PlanRequest) -> Result<String, String> {
    let (start, end) = request.endpoints(catalog)?;
    let (objectives, labels, changes) =
        mission::objectives(&request.missions, |id| catalog.cargo_node(id))?;

    let network = catalog.network()?;
    let (route, cargo) = if let Some(capacity) = request.capacity {
        let flown = request.missions.iter().filter(|mission| mission.included);
        let cargo = routing::Cargo {
            capacity,
            aboard: flown.map(|mission| i64::from(mission.aboard)).sum(),
            changes,
        };
        let (route, fit) = routing::plan_with_cargo(network, start, &objectives, end, &cargo)?;
        (route, Some(fit))
    } else {
        (routing::plan_to(network, start, &objectives, end)?, None)
    };
    let stops = route
        .legs
        .into_iter()
        .enumerate()
        .map(|(position, leg)| {
            let (mission, action) = labels[leg.objective];
            Stop {
                mission,
                action,
                location: &catalog.locations[objectives[leg.objective].node].id,
                number: position + 1,
                cost: leg.cost,
                approach: catalog.approach_body(&leg.path),
                path: leg
                    .path
                    .into_iter()
                    .map(|node| catalog.locations[node].id.as_str())
                    .collect(),
            }
        })
        .collect();

    let end = route.end_leg.map(|leg| EndStop {
        location: &catalog.locations[*leg.path.last().unwrap_or(&start)].id,
        cost: leg.cost,
        approach: catalog.approach_body(&leg.path),
        path: leg
            .path
            .into_iter()
            .map(|node| catalog.locations[node].id.as_str())
            .collect(),
    });
    serde_json::to_string(&Plan {
        total_cost: route.total_cost,
        total_jumps: route.total_jumps,
        exact: objectives.len() <= routing::EXACT_OBJECTIVES,
        stops,
        end,
        cargo,
    })
    .map_err(|error| error.to_string())
}

/// Splits the missions into shiploads. See [`runs::split`].
fn make_runs(catalog: &Catalog, request: &PlanRequest) -> Result<String, String> {
    let (start, end) = request.endpoints(catalog)?;
    let capacity = request
        .capacity
        .ok_or("Choose a ship to split the missions into runs.")?;
    let (objectives, labels, changes) =
        mission::objectives(&request.missions, |id| catalog.cargo_node(id))?;
    let mut missions: Vec<_> = request
        .missions
        .iter()
        .map(|mission| runs::Shipment {
            objectives: Vec::new(),
            aboard: if mission.included { mission.aboard } else { 0 },
        })
        .collect();
    for (objective, (mission, _)) in labels.into_iter().enumerate() {
        missions[mission].objectives.push(objective);
    }
    let freight = runs::Freight {
        objectives: &objectives,
        changes: &changes,
        missions: &missions,
        capacity,
    };
    let runs = runs::split(catalog.network()?, start, end, &freight)?;
    serde_json::to_string(&runs).map_err(|error| error.to_string())
}

#[derive(Deserialize)]
struct TelemetryRequest {
    passphrase: String,
    remember: bool,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

#[derive(Deserialize)]
struct GameInstallRequest {
    path: String,
}

#[derive(Clone)]
struct PhoneSharing {
    share: MobileShare,
    mobile_app: Router,
    port: u16,
}

type ApiError = (StatusCode, Json<serde_json::Value>);

fn api_error(status: StatusCode, message: String) -> ApiError {
    (status, Json(serde_json::json!({ "error": message })))
}

async fn plan_route(
    State(catalog): State<Arc<Catalog>>,
    Json(request): Json<PlanRequest>,
) -> Result<impl IntoResponse, ApiError> {
    planning_response(move || make_plan(&catalog, &request)).await
}

async fn runs_route(
    State(catalog): State<Arc<Catalog>>,
    Json(request): Json<PlanRequest>,
) -> Result<impl IntoResponse, ApiError> {
    planning_response(move || make_runs(&catalog, &request)).await
}

/// Each plan can take tens of megabytes and a processor core, so only a few are
/// worked out at once, however many a paired device asks for.
static PLANNING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

async fn planning_response(
    plan: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> Result<impl IntoResponse, ApiError> {
    let turn = PLANNING.acquire().await.ok();
    // The work carries on if the device gives up, and keeps its turn until then.
    let work = move || {
        let _turn = turn;
        plan()
    };
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| {
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not calculate the route.".into(),
            )
        })?
        .map(|plan| ([(header::CONTENT_TYPE, "application/json")], plan))
        .map_err(|error| api_error(StatusCode::UNPROCESSABLE_ENTITY, error))
}

async fn configure_telemetry(
    Extension(service): Extension<TelemetryService>,
    Json(request): Json<TelemetryRequest>,
) -> Result<Json<TelemetryStatus>, ApiError> {
    service
        .configure(request.passphrase, request.remember, request.enabled)
        .await
        .map(Json)
        .map_err(|error| api_error(StatusCode::UNPROCESSABLE_ENTITY, error))
}

async fn telemetry_status(
    Extension(service): Extension<TelemetryService>,
) -> Json<TelemetryStatus> {
    Json(service.status().await)
}

async fn pause_telemetry(Extension(service): Extension<TelemetryService>) -> Json<TelemetryStatus> {
    Json(service.pause().await)
}

async fn resume_telemetry(
    Extension(service): Extension<TelemetryService>,
) -> Result<Json<TelemetryStatus>, ApiError> {
    service
        .resume()
        .await
        .map(Json)
        .map_err(|error| api_error(StatusCode::UNPROCESSABLE_ENTITY, error))
}

async fn forget_telemetry(
    Extension(service): Extension<TelemetryService>,
) -> Json<TelemetryStatus> {
    Json(service.forget().await)
}

async fn game_install_response(
    operation: impl FnOnce() -> Result<GameInstallStatus, GameInstallError> + Send + 'static,
) -> Result<Json<GameInstallStatus>, ApiError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| {
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not access game installation settings.".into(),
            )
        })?
        .map(Json)
        .map_err(|error| {
            let status = match error {
                GameInstallError::InvalidPath(_) => StatusCode::UNPROCESSABLE_ENTITY,
                GameInstallError::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            api_error(status, error.to_string())
        })
}

async fn game_install_status() -> Result<Json<GameInstallStatus>, ApiError> {
    game_install_response(|| Ok(settings::game_install_status())).await
}

async fn configure_game_install(
    Json(request): Json<GameInstallRequest>,
) -> Result<Json<GameInstallStatus>, ApiError> {
    game_install_response(move || settings::set_game_install(Some(&request.path))).await
}

async fn reset_game_install() -> Result<Json<GameInstallStatus>, ApiError> {
    game_install_response(|| settings::set_game_install(None)).await
}

async fn phone_status(Extension(settings): Extension<PhoneSharing>) -> Json<Option<ShareInvite>> {
    Json(settings.share.status().await)
}

async fn start_phone_sharing(
    Extension(settings): Extension<PhoneSharing>,
) -> Result<Json<ShareInvite>, ApiError> {
    settings
        .share
        .start(settings.mobile_app, settings.port)
        .await
        .map(Json)
        .map_err(|error| api_error(StatusCode::SERVICE_UNAVAILABLE, error))
}

async fn stop_phone_sharing(Extension(settings): Extension<PhoneSharing>) -> StatusCode {
    settings.share.stop().await;
    StatusCode::NO_CONTENT
}

#[derive(Serialize)]
struct GameLogHauls {
    hauls: Vec<LoggedHaul>,
    ended: Vec<game_log::EndedMission>,
}

#[derive(Serialize)]
struct LoggedHaul {
    id: String,
    definition: String,
    title: String,
    /// Where all of its stops are, if that is known.
    system: Option<String>,
    objective: Option<String>,
    pickups: Vec<LoggedStop>,
    deliveries: Vec<LoggedStop>,
}

#[derive(Serialize)]
struct LoggedStop {
    location: Option<String>,
    /// The places to choose from if there are several.
    options: Vec<String>,
    completed: bool,
    objective: Option<String>,
}

#[derive(Deserialize)]
struct FreightMarkerReference {
    location: String,
    position: [f64; 3],
    // Use a zone-relative signature confirmed for only one contract's delivery.
    delivery_for: Option<String>,
    // Cargo that is known to be picked up here and not at another place that fits.
    #[serde(default)]
    pickup_of: Vec<String>,
}

/// The one system a contract's template names, such as `RedWind_Pyro_…`: all of its
/// stops are there.
fn contract_system<'a>(catalog: &'a Catalog, template: &str) -> Option<&'a str> {
    let named = |system: &str| {
        template.split('_').any(|word| {
            word.trim_end_matches(|digit: char| digit.is_ascii_digit())
                .eq_ignore_ascii_case(system)
        })
    };
    let systems: BTreeSet<&str> = catalog
        .locations
        .iter()
        .map(|location| location.system.as_str())
        .filter(|system| named(system))
        .collect();
    let mut systems = systems.into_iter();
    systems.next().filter(|_| systems.next().is_none())
}

/// The gateway station at a jump point, by the game's name for that: the system
/// it is in and the one it leads to, such as `OOC_JumpPoint_stanton_pyro`.
fn gateway_at<'a>(catalog: &'a Catalog, zone: &str) -> Option<&'a str> {
    let zone = zone.to_ascii_lowercase();
    let (_, ends) = zone.split_once("jumppoint_")?;
    let (system, to) = ends.split_once('_')?;
    let gateway = format!("{to} gateway");
    let found = catalog.locations.iter().find(|location| {
        location.system.eq_ignore_ascii_case(system)
            && location
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(&gateway))
    });
    found.map(|location| location.id.as_str())
}

/// Every place a marker can be at, as far as the log tells. There can be more than
/// one, because stations built alike have their freight elevators in the same spot.
fn places_for_marker<'a>(
    catalog: &'a Catalog,
    marker: &game_log::Marker,
    template: &str,
    definition: &str,
    pickup: bool,
) -> Vec<&'a str> {
    // The only freight elevators at a jump point are those of its gateway.
    let zone = marker.zone.as_deref();
    if let Some(gateway) = zone.and_then(|zone| gateway_at(catalog, zone)) {
        return vec![gateway];
    }
    let system = contract_system(catalog, template);
    let fitting: Vec<_> = catalog
        .freight_markers
        .iter()
        .filter(|reference| {
            reference
                .delivery_for
                .as_deref()
                .is_none_or(|contract| !pickup && definition.eq_ignore_ascii_case(contract))
                && reference
                    .position
                    .iter()
                    .zip(marker.position)
                    .map(|(expected, observed)| (expected - observed).powi(2))
                    .sum::<f64>()
                    <= 4.0
                && system.is_none_or(|expected| {
                    catalog
                        .node(&reference.location)
                        .is_ok_and(|node| catalog.locations[node].system == expected)
                })
        })
        .collect();
    let mut usual = fitting.iter().filter(|reference| {
        pickup
            && reference.pickup_of.iter().any(|cargo| {
                template
                    .split('_')
                    .any(|word| word.eq_ignore_ascii_case(cargo))
            })
    });
    if let (Some(place), None) = (usual.next(), usual.next()) {
        return vec![&place.location];
    }
    fitting
        .iter()
        .map(|reference| reference.location.as_str())
        .collect()
}

fn declared_stop_counts(template: &str) -> Option<(usize, usize)> {
    fn count(side: &str) -> Option<usize> {
        if side == "single" {
            return Some(1);
        }
        side.strip_prefix("multi")?
            .parse::<usize>()
            .ok()
            .filter(|count| (1..=routing::MAX_OBJECTIVES).contains(count))
    }
    let (pickup, delivery) = template.rsplit('_').next()?.split_once("to")?;
    Some((count(pickup)?, count(delivery)?))
}

fn map_logged_mission(catalog: &Catalog, mission: game_log::LoggedMission) -> LoggedHaul {
    let template = mission.template.to_ascii_lowercase();
    let markers = |items: Vec<game_log::Marker>, pickup| {
        items
            .into_iter()
            .map(|marker| {
                let places =
                    places_for_marker(catalog, &marker, &template, &mission.definition, pickup);
                let (location, options) = match places[..] {
                    [only] => (Some(only.to_owned()), Vec::new()),
                    _ => (None, places.into_iter().map(str::to_owned).collect()),
                };
                LoggedStop {
                    location,
                    options,
                    completed: marker.completed,
                    objective: marker.objective,
                }
            })
            .collect()
    };
    let mut pickups: Vec<_> = markers(mission.pickups, true);
    let mut deliveries: Vec<_> = markers(mission.deliveries, false);
    if let Some((expected_pickups, expected_deliveries)) = declared_stop_counts(&template) {
        for (stops, expected) in [
            (&mut pickups, expected_pickups),
            (&mut deliveries, expected_deliveries),
        ] {
            while stops.len() < expected {
                stops.push(LoggedStop {
                    location: None,
                    options: Vec::new(),
                    completed: false,
                    objective: None,
                });
            }
        }
    }
    LoggedHaul {
        id: mission.id,
        definition: mission.definition,
        title: mission.title,
        system: contract_system(catalog, &template).map(str::to_owned),
        objective: mission.objective,
        pickups,
        deliveries,
    }
}

async fn read_log_missions<T: Send + 'static>(
    read: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(read)
        .await
        .map_err(|_| {
            api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not read Game.log.".into(),
            )
        })?
        .map_err(|_| {
            api_error(
                StatusCode::NOT_FOUND,
                "The Star Citizen game log is unavailable.".into(),
            )
        })
}

async fn logged_hauls(
    State(catalog): State<Arc<Catalog>>,
    Extension(service): Extension<TelemetryService>,
) -> Result<Json<GameLogHauls>, ApiError> {
    // Copy the balances before the log is read, so that a contract that ends in
    // between is never missing from the log that they are compared with.
    let balances = service.balances();
    let (missions, mut ended) = read_log_missions(game_log::read_hauling).await?;
    balances.credit(&mut ended);
    let hauls = missions
        .into_iter()
        .filter_map(|mission| {
            is_hauling_template(&mission.template).then(|| map_logged_mission(&catalog, mission))
        })
        .collect();
    Ok(Json(GameLogHauls { hauls, ended }))
}

/// Whether the game calls a kind of contract like those about hauling.
fn is_hauling_template(template: &str) -> bool {
    let template = template.to_ascii_lowercase();
    template.contains("cargohauling") || template.contains("haulcargo")
}

async fn recent_missions(
    State(catalog): State<Arc<Catalog>>,
) -> Result<Json<Vec<LoggedHaul>>, ApiError> {
    let missions = read_log_missions(|| game_log::read_recent_accepted(10)).await?;
    Ok(Json(
        missions
            .into_iter()
            .map(|mission| map_logged_mission(&catalog, mission))
            .collect(),
    ))
}

async fn check_host(State(host): State<String>, request: Request, next: Next) -> Response {
    if request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        != Some(&host)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(origin) = request.headers().get(header::ORIGIN)
        && origin.as_bytes() != format!("http://{host}").as_bytes()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response.headers_mut().insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    response
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    #[tokio::test]
    async fn desktop_requests_are_checked_and_cannot_be_framed() {
        let app =
            Router::new()
                .route("/", get(|| async { "ok" }))
                .layer(middleware::from_fn_with_state(
                    "127.0.0.1:4173".to_string(),
                    check_host,
                ));
        let send = |host: &str, origin: Option<&str>| {
            let mut request = Request::get("/").header(header::HOST, host);
            if let Some(origin) = origin {
                request = request.header(header::ORIGIN, origin);
            }
            app.clone().oneshot(request.body(Body::empty()).unwrap())
        };

        for origin in [None, Some("http://127.0.0.1:4173")] {
            let response = send("127.0.0.1:4173", origin).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::X_FRAME_OPTIONS], "DENY");
        }
        let wrong_host = send("evil.example:4173", None).await.unwrap();
        assert_eq!(wrong_host.status(), StatusCode::FORBIDDEN);
        let foreign_origin = send("127.0.0.1:4173", Some("http://evil.example"))
            .await
            .unwrap();
        assert_eq!(foreign_origin.status(), StatusCode::FORBIDDEN);
    }
}

const PAGE: &str = include_str!("../web/index.html");

/// The hull model a ship's `scene.model` in `data/cargo-ships.json` points to.
fn ship_model(file: &str) -> Option<&'static [u8]> {
    macro_rules! models {
        ($($file:literal)*) => {
            match file {
                $($file => Some(include_bytes!(concat!("../web/models/", $file))),)*
                _ => None,
            }
        };
    }
    models!(
        "100i.glb"
        "125a.glb"
        "135c.glb"
        "300i.glb"
        "315p.glb"
        "325a.glb"
        "350r.glb"
        "400i.glb"
        "600i.glb"
        "600i-touring.glb"
        "890.glb"
        "a2-herc.glb"
        "andromeda.glb"
        "apollo-medivac.glb"
        "apollo-triage.glb"
        "aquila.glb"
        "asgard.glb"
        "aurora-2.glb"
        "aurora-2-cargo.glb"
        "aurora-cl.glb"
        "aurora-es.glb"
        "aurora-ln.glb"
        "aurora-lx.glb"
        "aurora-mr.glb"
        "aurora-se.glb"
        "avenger-titan.glb"
        "c1-spirit.glb"
        "c2-herc.glb"
        "c8-pisces.glb"
        "c8x-pisces.glb"
        "carrack.glb"
        "caterpillar.glb"
        "centaurus.glb"
        "clipper.glb"
        "corsair.glb"
        "csv-sm.glb"
        "cutlass-black.glb"
        "cutlass-blue.glb"
        "cutlass-red.glb"
        "cutter.glb"
        "cutter-rambler.glb"
        "cutter-scout.glb"
        "cyclone.glb"
        "f7c-hornet-2.glb"
        "fortune.glb"
        "freelancer.glb"
        "freelancer-dur.glb"
        "freelancer-max.glb"
        "freelancer-mis.glb"
        "galaxy-base.glb"
        "golem-ox.glb"
        "greycat-mfc.glb"
        "hammerhead.glb"
        "hermes.glb"
        "hull-a.glb"
        "hull-b.glb"
        "hull-c.glb"
        "hyun.glb"
        "idris-m.glb"
        "idris-p.glb"
        "intrepid.glb"
        "ironclad.glb"
        "ironclad-assault.glb"
        "liberator.glb"
        "m2-herc.glb"
        "m80.glb"
        "mole.glb"
        "moth.glb"
        "mpuv-c.glb"
        "mpuv-t.glb"
        "msr.glb"
        "mule.glb"
        "mustang-alpha.glb"
        "nomad.glb"
        "paladin.glb"
        "perseus.glb"
        "phoenix.glb"
        "polaris.glb"
        "prowler-utility.glb"
        "raft.glb"
        "railen.glb"
        "reclaimer.glb"
        "redeemer.glb"
        "reliant-kore.glb"
        "reliant-tana.glb"
        "retaliator.glb"
        "salvation.glb"
        "shiv.glb"
        "srv.glb"
        "starfarer.glb"
        "starfarer-gemini.glb"
        "starlancer-max.glb"
        "starlancer-tac.glb"
        "syulen.glb"
        "taurus.glb"
        "tiburon.glb"
        "tyilui.glb"
        "utv.glb"
        "valkyrie.glb"
        "vulture.glb"
        "zeus-cl.glb"
        "zeus-es.glb"
    )
}

fn font(file: &str) -> Option<&'static [u8]> {
    macro_rules! fonts {
        ($($file:literal)*) => {
            match file {
                $($file => Some(include_bytes!(concat!("../web/fonts/", $file))),)*
                _ => None,
            }
        };
    }
    fonts!(
        "barlow-400.woff2"
        "barlow-500.woff2"
        "barlow-600.woff2"
        "barlow-condensed-600.woff2"
    )
}

fn common_routes() -> Router<Arc<Catalog>> {
    Router::new()
        .route(
            "/style.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/community.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/community.js"),
                )
            }),
        )
        .route(
            "/community-hauls.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/community-hauls.js"),
                )
            }),
        )
        .route(
            "/community-live.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/community-live.js"),
                )
            }),
        )
        .route(
            "/community-panel.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/community-panel.js"),
                )
            }),
        )
        .route(
            "/feedback.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/feedback.js"),
                )
            }),
        )
        .route(
            "/update-news.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/update-news.js"),
                )
            }),
        )
        .route(
            "/live-telemetry.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/live-telemetry.js"),
                )
            }),
        )
        .route(
            "/mobile-share.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/mobile-share.js"),
                )
            }),
        )
        .route(
            "/haul-text.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/haul-text.js"),
                )
            }),
        )
        .route(
            "/hauls.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/hauls.js"),
                )
            }),
        )
        .route(
            "/plan-sync.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/plan-sync.js"),
                )
            }),
        )
        .route(
            "/location-picker.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/location-picker.js"),
                )
            }),
        )
        .route(
            "/mission-objective.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/mission-objective.js"),
                )
            }),
        )
        .route(
            "/runs.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/runs.js"),
                )
            }),
        )
        .route(
            "/earnings.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/earnings.js"),
                )
            }),
        )
        .route(
            "/flown-ship.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/flown-ship.js"),
                )
            }),
        )
        .route(
            "/mission-sync.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/mission-sync.js"),
                )
            }),
        )
        .route(
            "/ship-model.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/ship-model.js"),
                )
            }),
        )
        .route(
            "/models/{file}",
            get(|Path(file): Path<String>| async move {
                ship_model(&file)
                    .map(|model| ([(header::CONTENT_TYPE, "model/gltf-binary")], model))
                    .ok_or(StatusCode::NOT_FOUND)
            }),
        )
        .route(
            "/fonts/{file}",
            get(|Path(file): Path<String>| async move {
                font(&file)
                    .map(|font| ([(header::CONTENT_TYPE, "font/woff2")], font))
                    .ok_or(StatusCode::NOT_FOUND)
            }),
        )
        .route(
            "/game-location.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/game-location.js"),
                )
            }),
        )
        .route(
            "/cargo-route.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/cargo-route.js"),
                )
            }),
        )
        .route(
            "/mission-cargo.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/mission-cargo.js"),
                )
            }),
        )
        .route(
            "/loading-plan.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/loading-plan.js"),
                )
            }),
        )
        .route(
            "/crate-fit.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/crate-fit.js"),
                )
            }),
        )
        .route(
            "/crate-editor.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/crate-editor.js"),
                )
            }),
        )
        .route(
            "/cargo-diagram.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/cargo-diagram.js"),
                )
            }),
        )
        .route(
            "/bay-grid-view.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/bay-grid-view.js"),
                )
            }),
        )
        .route(
            "/cargo-scene-panel.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/cargo-scene-panel.js"),
                )
            }),
        )
        .route(
            "/cargo-scene-state.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/cargo-scene-state.js"),
                )
            }),
        )
        .route(
            "/cargo-scene-view.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/cargo-scene-view.js"),
                )
            }),
        )
        .route(
            "/board.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/board.js"),
                )
            }),
        )
        .route(
            "/board-text.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/board-text.js"),
                )
            }),
        )
        .route(
            "/hulls.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/hulls.js"),
                )
            }),
        )
        .route(
            "/hologram.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/hologram.js"),
                )
            }),
        )
        .route(
            "/map.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/map.js"),
                )
            }),
        )
        .route(
            "/api/map",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    include_str!("../data/map.json"),
                )
            }),
        )
        .route(
            "/api/cargo-ships",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    include_str!("../data/cargo-ships.json"),
                )
            }),
        )
        .route(
            "/api/plan",
            post(plan_route).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/api/runs",
            post(runs_route).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route("/api/logged-hauls", get(logged_hauls))
}

/// Everything a paired device can reach.
fn mobile_app(
    catalog: Arc<Catalog>,
    telemetry: TelemetryService,
    shared_plan: &SharedPlan,
    board: &Board,
    feedback: &Feedback,
) -> Router {
    common_routes()
        .route(
            "/",
            get(|| async { Html(PAGE.replacen("<html ", "<html data-companion=\"paired\" ", 1)) }),
        )
        .route("/api/mobile-telemetry", get(telemetry_status))
        .layer(Extension(telemetry))
        .merge(shared_plan.routes())
        .merge(board.routes())
        .merge(feedback.routes(Side::Paired))
        .with_state(catalog)
}

/// What brings its own routes along.
struct Services<'a> {
    shared_plan: &'a SharedPlan,
    board: &'a Board,
    updater: &'a update::Updater,
    community: &'a community::Community,
    feedback: &'a Feedback,
}

/// Everything the player can do on this computer, at `host` only.
fn desktop_app(
    host: String,
    catalog: Arc<Catalog>,
    telemetry: TelemetryService,
    sharing: PhoneSharing,
    services: &Services,
) -> Router {
    common_routes()
        .merge(services.updater.routes())
        .merge(services.community.routes())
        .route("/", get(|| async { Html(PAGE) }))
        .route("/api/recent-missions", get(recent_missions))
        .route(
            "/api/game-install",
            get(game_install_status)
                .put(configure_game_install)
                .delete(reset_game_install),
        )
        .route(
            "/api/telemetry",
            get(telemetry_status)
                .post(configure_telemetry)
                .delete(forget_telemetry),
        )
        .route("/api/telemetry/pause", post(pause_telemetry))
        .route("/api/telemetry/resume", post(resume_telemetry))
        .route(
            "/api/mobile-share",
            get(phone_status)
                .post(start_phone_sharing)
                .delete(stop_phone_sharing),
        )
        .layer(DefaultBodyLimit::max(16_384))
        .layer(Extension(telemetry))
        .layer(Extension(sharing))
        .merge(services.shared_plan.routes())
        .merge(services.board.routes())
        .merge(services.feedback.routes(Side::Computer))
        .with_state(catalog)
        .layer(middleware::from_fn_with_state(host, check_host))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let no_tray = match args.as_slice() {
        [] => false,
        [arg] if arg == "--no-tray" => true,
        [arg] if arg == "--version" => {
            println!("{}", update::version_line());
            return Ok(());
        }
        [arg] if arg == "--help" => {
            println!("Usage: star-map-companion [--no-tray | --version | --help]");
            return Ok(());
        }
        _ => return Err("Usage: star-map-companion [--no-tray | --version | --help]".into()),
    };
    let port = std::env::var("STAR_MAP_PORT")
        .ok()
        .map(|value| value.parse::<u16>())
        .transpose()?
        .unwrap_or(4173);
    let updater = update::Updater::new();
    let restarted = update::restarted();
    let listener = match instance::listen(port, restarted).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            return instance::port_taken(port, no_tray, restarted).await;
        }
        Err(error) => return Err(error.into()),
    };
    let address = listener.local_addr()?;
    let catalog = Arc::new(Catalog::load()?);
    let telemetry = TelemetryService::new();
    let shared_plan = SharedPlan::open(address.port());
    let community = community::Community::new(address.port());
    let feedback = Feedback::new(catalog.clone(), &shared_plan, &community);
    let board = Board::new(&telemetry, &community);
    let mobile_app = mobile_app(
        catalog.clone(),
        telemetry.clone(),
        &shared_plan,
        &board,
        &feedback,
    );
    let sharing = PhoneSharing {
        share: MobileShare::default(),
        mobile_app,
        port: address.port(),
    };
    let share = sharing.share.clone();
    let app = desktop_app(
        address.to_string(),
        catalog,
        telemetry.clone(),
        sharing,
        &Services {
            shared_plan: &shared_plan,
            board: &board,
            updater: &updater,
            community: &community,
            feedback: &feedback,
        },
    );
    let url = format!("http://{address}");
    println!("Star Map Companion → {url}");
    updater.start();
    community.start();
    community.share(&telemetry);
    community.haul(&shared_plan);
    let quit = async {
        if no_tray {
            std::future::pending::<()>().await;
        }
        tray::run(url, !restarted).await;
    };
    let restart = instance::serve(listener, app, async {
        let restart = tokio::select! {
            () = quit => false,
            () = updater.restart_requested() => true,
        };
        // The party shouldn't see for longer where and how the player was.
        community.close().await;
        // Answer the devices that wait for a change to the plan or the board.
        shared_plan.close();
        board.close();
        restart
    })
    .await?;
    if restart {
        share.stop().await;
        tray::close();
        return Err(updater.relaunch(address.port()).into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn delivery_plan(catalog: &Catalog, start: &str, destination: &str) -> Value {
        let request = serde_json::from_value(json!({
            "start": start, "missions": [{ "delivery": destination }]
        }))
        .unwrap();
        serde_json::from_str(&make_plan(catalog, &request).unwrap()).unwrap()
    }

    #[test]
    fn serves_every_ship_model_the_cargo_data_names() {
        let data: Value = serde_json::from_str(include_str!("../data/cargo-ships.json")).unwrap();
        let ships = data["ships"].as_array().unwrap();
        let models: Vec<_> = ships
            .iter()
            .filter_map(|ship| ship["scene"]["model"].as_str())
            .collect();
        assert_eq!(models.len(), ships.len());
        for model in models {
            let file = model.strip_prefix("/models/").unwrap();
            assert!(ship_model(file).unwrap().starts_with(b"glTF"), "{file}");
        }
        assert!(ship_model("../main.rs").is_none());
    }

    #[tokio::test]
    async fn serves_every_font_the_stylesheet_uses() {
        use tower::ServiceExt;

        let app = common_routes().with_state(Arc::new(Catalog::load().unwrap()));
        let send = |file: &str| {
            let request = Request::get(format!("/fonts/{file}"));
            app.clone()
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
        };

        for file in [
            "barlow-400.woff2",
            "barlow-500.woff2",
            "barlow-600.woff2",
            "barlow-condensed-600.woff2",
        ] {
            let response = send(file).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{file}");
            assert_eq!(response.headers()[header::CONTENT_TYPE], "font/woff2");
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert!(body.starts_with(b"wOF2"), "{file}");
        }
        let unknown = send("barlow-700.woff2").await.unwrap();
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn each_outpost_has_its_celestial_body_as_an_approach() {
        let catalog: Catalog = serde_json::from_str(include_str!("../data/map.json")).unwrap();
        for outpost in catalog
            .locations
            .iter()
            .filter(|site| site.kind == "outpost")
        {
            let body = outpost.body.as_deref().unwrap();
            let plan = delivery_plan(&catalog, "checkmate", &outpost.id);
            let stops = plan["stops"].as_array().unwrap();
            assert_eq!(stops.len(), 1);
            assert_eq!(stops[0]["approach"], body);
            let path = stops[0]["path"].as_array().unwrap();
            assert_eq!(path[path.len() - 2], body);
            assert_eq!(path.last().unwrap(), outpost.id.as_str());
        }
    }

    #[test]
    fn plans_share_one_network_and_keep_reporting_an_invalid_gate_pairing() {
        let mut catalog = Catalog::load().unwrap();
        delivery_plan(&catalog, "everus", "checkmate");
        let network: *const _ = catalog.network().unwrap();
        delivery_plan(&catalog, "checkmate", "levski");
        assert!(std::ptr::eq(network, catalog.network().unwrap()));

        let gate = catalog.node("stanton-pyro").unwrap();
        catalog.locations[gate].gate_to = Some("Nyx".into());
        catalog.network = OnceLock::new();
        let request = serde_json::from_value(json!({ "start": "everus", "missions": [] })).unwrap();
        for _ in 0..2 {
            let error = make_plan(&catalog, &request).unwrap_err();
            assert!(error.starts_with("Invalid jump gate pairing:"), "{error}");
        }
    }

    #[test]
    fn an_already_reached_body_does_not_require_another_approach() {
        let catalog: Catalog = serde_json::from_str(include_str!("../data/map.json")).unwrap();
        for origin in ["hurston", "lorville"] {
            let plan = delivery_plan(&catalog, origin, "greycat-stanton-i-production-complex-b");
            assert!(plan["stops"][0].get("approach").is_none());
        }
    }

    #[test]
    fn routes_to_the_paired_gate_for_each_cargo_system() {
        let catalog: Catalog = serde_json::from_str(include_str!("../data/map.json")).unwrap();
        for (origin, destination, departure_gate, arrival_gate) in [
            ("everus", "checkmate", "stanton-pyro", "pyro-stanton"),
            ("checkmate", "everus", "pyro-stanton", "stanton-pyro"),
            ("everus", "levski", "stanton-nyx", "nyx-stanton"),
            ("levski", "everus", "nyx-stanton", "stanton-nyx"),
            ("ruin", "levski", "pyro-nyx", "nyx-pyro"),
            ("levski", "ruin", "nyx-pyro", "pyro-nyx"),
        ] {
            let plan = delivery_plan(&catalog, origin, destination);
            let path = plan["stops"][0]["path"].as_array().unwrap();
            let system = |id: &Value| {
                let node = catalog.node(id.as_str().unwrap()).unwrap();
                &catalog.locations[node].system
            };
            let crossings: Vec<_> = path
                .windows(2)
                .filter(|pair| system(&pair[0]) != system(&pair[1]))
                .collect();
            assert_eq!(
                crossings,
                vec![&[json!(departure_gate), json!(arrival_gate)][..]]
            );
        }
    }

    #[test]
    fn delivery_to_a_gateway_station_does_not_cross_the_adjacent_jump_point() {
        let catalog: Catalog = serde_json::from_str(include_str!("../data/map.json")).unwrap();
        let plan = delivery_plan(&catalog, "checkmate", "pyro-nyx-gateway");
        let stop = &plan["stops"][0];
        assert_eq!(stop["location"], "pyro-nyx-gateway");
        assert!(
            !stop["path"]
                .as_array()
                .unwrap()
                .contains(&json!("nyx-pyro"))
        );
    }

    #[test]
    fn levski_is_the_next_waypoint_after_either_nyx_jump() {
        let catalog = Catalog::load().unwrap();
        for (origin, arrival) in [
            ("everus", "nyx-stanton"),
            ("lazarus-phoenix-iii", "nyx-pyro"),
            ("nyx-stanton", "nyx-stanton"),
            ("nyx-pyro", "nyx-pyro"),
        ] {
            let plan = delivery_plan(&catalog, origin, "levski");
            let stop = &plan["stops"][0];
            let path = stop["path"].as_array().unwrap();
            assert_eq!(&path[path.len() - 2..], &[json!(arrival), json!("levski")]);
            assert!(!path.contains(&json!("delamar")));
            assert!(stop.get("approach").is_none());
        }
    }

    #[test]
    fn plan_accepts_128_actions_with_multiple_pickups_per_mission() {
        let catalog = Catalog::load().unwrap();
        let manifest = json!({
            "pickups": [{"location": "baijini"}, {"location": "everus"}],
            "deliveries": [{"location": "checkmate"}, {"location": "levski"}],
        });
        let mut missions = vec![manifest; 32];
        let request =
            serde_json::from_value(json!({"start": "orison", "missions": &missions})).unwrap();
        let plan: Value = serde_json::from_str(&make_plan(&catalog, &request).unwrap()).unwrap();
        assert_eq!(plan["exact"], false);
        let stops = plan["stops"].as_array().unwrap();
        assert_eq!(stops.len(), 128);
        for mission in 0..32 {
            let actions: Vec<_> = stops
                .iter()
                .filter(|stop| stop["mission"] == mission)
                .map(|stop| stop["action"].as_str().unwrap())
                .collect();
            assert_eq!(actions, ["pickup", "pickup", "delivery", "delivery"]);
        }

        missions.push(json!({"delivery": "levski"}));
        let request =
            serde_json::from_value(json!({"start": "orison", "missions": missions})).unwrap();
        assert_eq!(
            make_plan(&catalog, &request).unwrap_err(),
            "At most 128 pending mission stops are supported."
        );
    }

    #[test]
    fn logged_jacksons_swap_delivery_routes_via_monox() {
        let catalog = Catalog::load().unwrap();
        let location = identify_freight_marker(
            &catalog,
            &marker([383115.366423, -245829.717381, -272467.223889], None),
            "redwind_pyro_",
            "ef4a40cc-dc5e-409b-aa7f-a1670f6f7608",
            false,
        )
        .unwrap();
        assert_eq!(location, "jacksons-swap");
        let plan = delivery_plan(&catalog, "starlight-service-station", location);
        let stop = &plan["stops"][0];
        assert_eq!(stop["location"], "jacksons-swap");
        assert_eq!(stop["approach"], "monox");
        assert_eq!(plan["total_jumps"], 0);
    }

    /// The place, if there is only one that fits.
    fn identify_freight_marker<'a>(
        catalog: &'a Catalog,
        marker: &game_log::Marker,
        template: &str,
        definition: &str,
        pickup: bool,
    ) -> Option<&'a str> {
        match places_for_marker(catalog, marker, template, definition, pickup)[..] {
            [only] => Some(only),
            _ => None,
        }
    }

    fn marker(position: [f64; 3], zone: Option<&str>) -> game_log::Marker {
        game_log::Marker {
            position,
            zone: zone.map(str::to_owned),
            completed: false,
            objective: None,
        }
    }

    #[test]
    fn freight_marker_matching_uses_three_coordinates_and_requires_disambiguation() {
        let catalog = Catalog::load().unwrap();
        let sunset_mesa = [373539.798854, -262716.041903, -269591.417313];
        assert_eq!(
            identify_freight_marker(&catalog, &marker(sunset_mesa, None), "", "", false),
            Some("sunset-mesa")
        );
        assert!(
            identify_freight_marker(
                &catalog,
                &marker([0.0, 0.0, sunset_mesa[2]], None),
                "",
                "",
                false
            )
            .is_none()
        );
        let gateway = [-19162.107349, -37842.049299, 6727.802807];
        assert!(identify_freight_marker(&catalog, &marker(gateway, None), "", "", true).is_none());
        assert_eq!(
            declared_stop_counts("redwind_pyro_cargohauling_singletomulti4"),
            Some((1, 4))
        );
    }

    #[test]
    fn stations_in_the_same_spot_are_told_apart_or_offered() {
        let catalog = Catalog::load().unwrap();
        let gateway = [-19162.107349, -37842.049299, 6727.802807];
        let find = |template: &str, zone, pickup| {
            places_for_marker(&catalog, &marker(gateway, zone), template, "", pickup)
        };
        let both = ["pyro-stanton-gateway", "pyro-nyx-gateway"];
        let waste = "redwind_pyro_bulkgrade_solar_hh_stationtoruin_waste_cargohauling_atob";
        let carbon = "anyone_pyro_stationtostation_carbon_cargohauling_multi2tosingle";
        for pickup in [true, false] {
            assert_eq!(find(waste, None, pickup), both);
            assert_eq!(
                find(waste, Some("jumppoint_pyro_stanton"), pickup),
                both[..1]
            );
            assert_eq!(find(waste, Some("jumppoint_pyro_nyx"), pickup), both[1..]);
        }
        // Where cargo is known to come from only decides about pickups, and what
        // the log says counts for more.
        assert_eq!(find(carbon, None, true), both[..1]);
        assert_eq!(find(carbon, None, false), both);
        assert_eq!(find(carbon, Some("jumppoint_pyro_nyx"), true), both[1..]);
    }

    #[test]
    fn a_contract_that_names_one_system_stays_in_it() {
        let catalog = Catalog::load().unwrap();
        for (template, system) in [
            (
                "redwind_pyro_bulkgrade_solar_waste_cargohauling_atob",
                Some("Pyro"),
            ),
            ("haulcargo_atob_stanton2_bulk", Some("Stanton")),
            ("haulcargo_nyx_small", Some("Nyx")),
            ("haulcargo_pyro_to_nyx_small", None),
            ("haulcargo_atob_interstellar_bulk", None),
            ("haulcargo_pyrotechnics", None),
            ("", None),
        ] {
            assert_eq!(contract_system(&catalog, template), system, "{template}");
        }
    }

    #[test]
    fn every_gateway_is_known_by_the_name_of_its_jump_point() {
        let catalog = Catalog::load().unwrap();
        // The place says nothing here: it isn't known for most of them.
        let find = |zone| {
            let marker = marker([1.0, 2.0, 3.0], Some(zone));
            identify_freight_marker(&catalog, &marker, "haulcargo_atob", "", false)
        };
        let mut found = Vec::new();
        for (zone, gateway) in [
            ("OOC_JumpPoint_stanton_pyro", "stanton-pyro-gateway"),
            ("OOC_JumpPoint_stanton_terra", "terra-gateway"),
            ("OOC_JumpPoint_stanton_magnus", "stanton-nyx-gateway"),
            ("jumppoint_pyro_stanton", "pyro-stanton-gateway"),
            ("jumppoint_pyro_nyx", "pyro-nyx-gateway"),
            ("jumppoint_nyx_pyro", "nyx-pyro-gateway"),
            ("jumppoint_nyx_castra", "nyx-stanton-gateway"),
        ] {
            assert_eq!(find(zone), Some(gateway));
            found.push(gateway);
        }
        assert_eq!(find("jumppoint_stanton_nyx"), Some("stanton-nyx-gateway"));
        assert_eq!(find("jumppoint_nyx_stanton"), Some("nyx-stanton-gateway"));
        for other in ["JumpPoint_Permanent", "jumppoint_pyro_terra", "pyro6", ""] {
            assert_eq!(find(other), None);
        }
        let all = catalog.locations.iter().map(|location| &*location.id);
        let mut all: Vec<_> = all.filter(|id| id.ends_with("-gateway")).collect();
        all.sort_unstable();
        found.sort_unstable();
        assert_eq!(found, all);
    }

    #[test]
    fn a_carbon_contract_to_gaslight_finds_both_pickups() {
        let catalog = Catalog::load().unwrap();
        let mission = game_log::LoggedMission {
            id: "03a29037".into(),
            definition: "ebbd2b42-76e6-4b40-9605-2cc05cf58286".into(),
            template: "RedWind_Pyro_BulkGrade_Solar_CFP_StationToStation_Carbon_CargoHauling_Multi2ToSingle".into(),
            title: "Senior | Stellar Large Haul | to Gaslight".into(),
            pickups: vec![
                marker([-9820981.550034, 7015084.128475, 18513515.236622], None),
                marker([-19162.107349, -37842.049299, 6727.802807], None),
            ],
            deliveries: vec![marker(
                [-19125581.196750, 10432690.747529, 17665446.105198],
                None,
            )],
            objective: None,
        };
        let haul = map_logged_mission(&catalog, mission);
        let places = |stops: &[LoggedStop]| -> Vec<Option<String>> {
            stops.iter().map(|stop| stop.location.clone()).collect()
        };
        let pickups = [
            Some("rats-nest".into()),
            Some("pyro-stanton-gateway".into()),
        ];
        assert_eq!(places(&haul.pickups), pickups);
        assert_eq!(places(&haul.deliveries), [Some("gaslight".into())]);
    }

    #[test]
    fn interstellar_markers_match_their_site_across_systems() {
        let catalog = Catalog::load().unwrap();
        for (position, expected) in [
            (
                [-268240.061391, 273048.189465, 151651.311267],
                "lazarus-phoenix-iii",
            ),
            (
                [-599666.542127, 4147667.520633, -2174784.16814],
                "cru-l4-shallow-fields",
            ),
            (
                [3996779.092555, 1989648.872177, -2796440.785984],
                "cru-l5-beautiful-glen",
            ),
            (
                [114791.995016, 219661.083537, 210466.567686],
                "hdms-woodruff",
            ),
            (
                [-140696.033869, 287921.599109, -116687.783422],
                "hdms-perlman",
            ),
        ] {
            assert_eq!(
                identify_freight_marker(&catalog, &marker(position, None), "", "", false),
                Some(expected),
            );
        }
        let woodruff_position = [114791.995016, 219661.083537, 210466.567686];
        assert!(
            identify_freight_marker(
                &catalog,
                &marker(woodruff_position, None),
                "redwind_pyro_",
                "",
                false
            )
            .is_none()
        );
    }

    #[test]
    fn levski_freight_marker_is_specific_to_the_lazarus_delivery() {
        let catalog = Catalog::load().unwrap();
        let position = [333.000001, -91.5, -433.75];
        let organics_haul = "2701ce42-2812-4ee2-b170-250a73d3c82a";
        assert_eq!(
            identify_freight_marker(&catalog, &marker(position, None), "", organics_haul, false),
            Some("levski")
        );
        assert!(
            identify_freight_marker(&catalog, &marker(position, None), "", "", false).is_none()
        );
        assert!(
            identify_freight_marker(&catalog, &marker(position, None), "", organics_haul, true)
                .is_none()
        );
    }

    #[test]
    fn a_plan_with_capacity_reports_whether_the_cargo_fits() {
        let catalog = Catalog::load().unwrap();
        let mut request = json!({
            "start": "everus",
            "missions": [
                {
                    "pickups": [{"location": "everus", "load": 30}],
                    "deliveries": [{"location": "levski", "load": 30}],
                },
                { "aboard": 20, "deliveries": [{"location": "checkmate", "load": 20}] },
                { "aboard": 99, "included": false, "delivery": "levski" },
            ],
        });
        let plan = |request: &Value| -> Value {
            let request = serde_json::from_value(request.clone()).unwrap();
            serde_json::from_str(&make_plan(&catalog, &request).unwrap()).unwrap()
        };
        let free = plan(&request);
        assert!(free.get("cargo").is_none());

        request["capacity"] = json!(50);
        let roomy = plan(&request);
        assert_eq!(roomy["cargo"], json!({"peak": 50, "fits": true}));
        assert_eq!(roomy["stops"], free["stops"]);

        request["capacity"] = json!(30);
        let tight = plan(&request);
        assert_eq!(tight["cargo"], json!({"peak": 30, "fits": true}));
        assert_eq!(tight["stops"][0]["location"], "checkmate");

        request["capacity"] = json!(29);
        let full = plan(&request);
        assert_eq!(full["cargo"], json!({"peak": 50, "fits": false}));
        assert_eq!(full["stops"], free["stops"]);
    }

    #[tokio::test]
    async fn runs_split_missions_and_explain_what_is_missing() {
        use tower::ServiceExt;

        let app = common_routes().with_state(Arc::new(Catalog::load().unwrap()));
        let send = async |body: Value| {
            let request = Request::post("/api/runs")
                .header(header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(body.to_string()));
            let response = app.clone().oneshot(request.unwrap()).await.unwrap();
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX);
            let body: Value = serde_json::from_slice(&body.await.unwrap()).unwrap();
            (status, body)
        };
        let haul = |load: u32| {
            json!({
                "pickups": [{"location": "everus", "load": load}],
                "deliveries": [{"location": "baijini", "load": load}],
            })
        };
        let mut skipped = haul(1);
        skipped["included"] = json!(false);
        let aboard = json!({
            "aboard": 6, "deliveries": [{"location": "levski", "load": 6}],
        });
        let missions = json!([haul(5), skipped, haul(11), haul(5), aboard]);

        let mut request = json!({"start": "everus", "missions": missions, "capacity": 10});
        let (status, body) = send(request.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({"runs": [[4], [0, 3]], "too_large": [2]}));

        for capacity in [json!(0), Value::Null] {
            request["capacity"] = capacity;
            let (status, body) = send(request.clone()).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(body["error"].as_str().unwrap().starts_with("Choose a ship"));
        }
        let (status, body) = send(json!({"start": "everus", "missions": [], "capacity": 1})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({"runs": [], "too_large": []}));
    }
}
