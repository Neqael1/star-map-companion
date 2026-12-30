use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    env,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

const MAX_LOG_BYTES: u64 = 12 * 1024 * 1024;
/// How much of the start of a longer log is read, where the player signs in.
const START_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LoggedMission {
    pub id: String,
    pub definition: String,
    pub template: String,
    pub title: String,
    pub pickups: Vec<Marker>,
    pub deliveries: Vec<Marker>,
    pub objective: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Marker {
    pub position: [f64; 3],
    /// The game's name for what the position is measured from, if the log gives it.
    pub zone: Option<String>,
    pub completed: bool,
    pub objective: Option<String>,
}

/// A contract the game has closed, with its `CompletionType` such as Complete, Abandon, or Fail.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EndedMission {
    pub id: String,
    pub outcome: String,
    /// When it ended, in Unix milliseconds.
    pub at: Option<i64>,
    /// What it paid, where the balance leaves no doubt. The log itself never says.
    pub earned: Option<i64>,
}

#[derive(Default)]
struct MissionBuilder {
    definition: String,
    template: String,
    title: String,
    pickups: Vec<Marker>,
    deliveries: Vec<Marker>,
    objective: Option<String>,
    named_objectives: HashMap<String, String>,
    completed_objectives: HashSet<String>,
    marker_ids: HashSet<String>,
    pickup_objective_ids: Vec<String>,
    delivery_objective_ids: Vec<String>,
}

/// Read the open hauling contracts, and every contract that has ended, from the Game.log tail.
pub fn read_hauling() -> Result<(Vec<LoggedMission>, Vec<EndedMission>), String> {
    let contents = read_log_tail()?;
    let text = String::from_utf8_lossy(&contents);
    Ok((
        parse_lines_with(text.lines(), false),
        ended_missions(text.lines()),
    ))
}

pub fn ended_missions<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<EndedMission> {
    lines
        .filter(|line| line.contains("<EndMission>"))
        .filter_map(|line| {
            Some(EndedMission {
                id: field(line, "MissionId")?,
                outcome: field(line, "CompletionType").unwrap_or_default(),
                at: line_time(line),
                earned: None,
            })
        })
        .collect()
}

/// Read the UTC time that starts a log line, such as `<2026-12-23T09:47:02.462Z>`,
/// as Unix milliseconds.
pub fn line_time(line: &str) -> Option<i64> {
    let (time, _) = line.trim_start().strip_prefix('<')?.split_once("Z>")?;
    let (date, clock) = time.split_once('T')?;
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, "0"));
    let [year, month, day] = numbers(date.split('-'))?;
    let [hour, minute, second] = numbers(clock.split(':'))?;
    // A leap second is written as :60.
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
        || !fraction.bytes().all(|digit| digit.is_ascii_digit())
    {
        return None;
    }
    let millis: i64 = format!("{fraction:0<3}").get(..3)?.parse().ok()?;
    // Count the years from March, so that a leap day is the last day of its year.
    let years = if month > 2 { year } else { year - 1 };
    let leap_days = years / 4 - years / 100 + years / 400;
    let days = years * 365 + leap_days + ((month + 9) % 12 * 306 + 5) / 10 + day - 1;
    const DAYS_TO_1970: i64 = 719_468;
    Some((((days - DAYS_TO_1970) * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
}

fn numbers<'a>(parts: impl Iterator<Item = &'a str>) -> Option<[i64; 3]> {
    let parts = parts
        .map(|part| part.parse().ok().filter(|number| *number >= 0))
        .collect::<Option<Vec<i64>>>()?;
    parts.try_into().ok()
}

/// Read the most recently accepted missions still represented in the retained Game.log tail.
/// Missions with no recoverable cargo markers are included so their recorded objective text
/// remains available as test data.
pub fn read_recent_accepted(limit: usize) -> Result<Vec<LoggedMission>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let contents = read_log_tail()?;
    Ok(last_accepted(&contents, limit))
}

/// The log as the importer reads it, and what comes before that.
#[derive(Default)]
pub struct Recent {
    /// The start of a log that is too long to be read as a whole.
    pub start: String,
    pub text: String,
}

/// Read the same part of the Game.log as the importer does, for a report about it.
pub fn read_recent() -> Result<Recent, String> {
    let tail = read_log_tail()?;
    let mut start = Vec::new();
    if let Ok(file) = File::open(crate::settings::game_log_path()?) {
        let is_longer = file.metadata().is_ok_and(|it| it.len() > MAX_LOG_BYTES);
        if is_longer {
            let _ = file.take(START_BYTES).read_to_end(&mut start);
        }
    }
    Ok(Recent {
        start: String::from_utf8_lossy(&start).into_owned(),
        text: String::from_utf8_lossy(&tail).into_owned(),
    })
}

/// What the importer reads of one contract, also of one that has ended.
pub fn read_contract(text: &str, id: &str) -> Option<LoggedMission> {
    let find = |include_ended| {
        let missions = parse_lines_with(text.lines(), include_ended);
        missions.into_iter().find(|mission| mission.id == id)
    };
    find(false).or_else(|| find(true))
}

fn read_log_tail() -> Result<Vec<u8>, String> {
    let path = crate::settings::game_log_path()?;
    if !path.is_file() {
        return Err("The Star Citizen Game.log file is unavailable.".into());
    }
    let mut file = File::open(&path).map_err(|_| {
        format!(
            "Could not open the Star Citizen Game.log at {}.",
            path.display()
        )
    })?;
    let file_len = file
        .metadata()
        .map_err(|_| "Could not inspect the Star Citizen Game.log.".to_owned())?
        .len();
    let start = file_len.saturating_sub(MAX_LOG_BYTES);
    file.seek(SeekFrom::Start(start))
        .map_err(|_| "Could not seek in the Star Citizen Game.log.".to_owned())?;

    let mut contents = Vec::with_capacity((file_len - start) as usize);
    file.take(MAX_LOG_BYTES)
        .read_to_end(&mut contents)
        .map_err(|_| "Could not read the Star Citizen Game.log.".to_owned())?;
    if start != 0
        && let Some(newline) = contents.iter().position(|byte| *byte == b'\n')
    {
        contents.drain(..=newline);
    }

    Ok(contents)
}

fn last_accepted(contents: &[u8], limit: usize) -> Vec<LoggedMission> {
    let text = String::from_utf8_lossy(contents);
    let missions = parse_lines_with(text.lines(), true);
    let start = missions.len().saturating_sub(limit);
    missions.into_iter().skip(start).collect()
}

pub(crate) fn default_log_path() -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        let program_files = env::var_os("ProgramFiles").ok_or_else(|| {
            "Enter your Star Citizen installation path to find Game.log.".to_owned()
        })?;
        Ok(PathBuf::from(program_files).join("Roberts Space Industries/StarCitizen/LIVE/Game.log"))
    }

    #[cfg(not(target_os = "windows"))]
    {
        let home = env::var_os("HOME").ok_or_else(|| {
            "Enter your Star Citizen installation path to find Game.log.".to_owned()
        })?;
        Ok(PathBuf::from(home).join(
            "Games/star-citizen/drive_c/Program Files/Roberts Space Industries/StarCitizen/LIVE/Game.log",
        ))
    }
}

#[cfg(test)]
fn parse_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<LoggedMission> {
    parse_lines_with(lines, false)
}

pub fn parse_lines_with<'a>(
    lines: impl Iterator<Item = &'a str>,
    include_ended: bool,
) -> Vec<LoggedMission> {
    let mut missions = HashMap::<String, MissionBuilder>::new();
    let mut ended = HashSet::new();
    let mut accepted_order = Vec::new();
    let mut accepted_without_id = 0usize;
    let mut zone_names = HashMap::<String, String>::new();

    for line in lines {
        if let Some((id, name)) = named_zone(line) {
            zone_names.insert(id, name);
        }
        if include_ended
            && line.contains("<SHUDEvent_OnNotification>")
            && let Some(title) = notification_title(line, "Contract Accepted:")
        {
            let id = field(line, "MissionId").unwrap_or_else(|| {
                accepted_without_id += 1;
                format!("accepted-history-{}", accepted_without_id)
            });
            accepted_order.retain(|accepted| accepted != &id);
            accepted_order.push(id.clone());
            missions.entry(id).or_default().title = title;
            continue;
        }
        if line.contains("<EndMission>")
            && let Some(id) = field(line, "MissionId")
        {
            ended.insert(id);
        }
        if line.contains("<SHUDEvent_OnNotification>")
            && let Some(id) = field(line, "MissionId")
        {
            if let Some(title) = notification_title(line, "Contract Accepted:") {
                missions.entry(id.clone()).or_default().title = title;
            }
            if let Some(objective) = notification_title(line, "New Objective:") {
                let mission = missions.entry(id).or_default();
                mission.objective = Some(objective.clone());
                if let Some(objective_id) = field(line, "ObjectiveId")
                    && !objective_id.is_empty()
                {
                    mission.named_objectives.insert(objective_id, objective);
                }
            }
        }
        if let Some((id, objective_id)) = completed_objective(line) {
            missions
                .entry(id)
                .or_default()
                .completed_objectives
                .insert(objective_id);
        }
        if !line.contains("<CLocalMissionPhaseMarker::CreateMarker>") {
            continue;
        }

        let Some(id) = field(line, "missionId") else {
            continue;
        };
        let Some(objective_id) = field(line, "objectiveId") else {
            continue;
        };
        let pickup = objective_id.starts_with("pickup_");
        let delivery = objective_id.starts_with("dropoff_");
        if !pickup && !delivery {
            continue;
        }
        let Some(position) = field(line, "position").and_then(|value| position(&value)) else {
            continue;
        };

        let mission = missions.entry(id).or_default();
        if !mission.marker_ids.insert(objective_id.clone()) {
            continue;
        }
        if mission.template.is_empty() {
            mission.template = field(line, "contract").unwrap_or_default();
            mission.definition = field(line, "contractDefinitionId").unwrap_or_default();
        }
        if pickup {
            mission.pickups.push(Marker {
                position,
                zone: field(line, "zoneHostId"),
                completed: mission.completed_objectives.contains(&objective_id),
                objective: None,
            });
            mission.pickup_objective_ids.push(objective_id);
        } else {
            mission.deliveries.push(Marker {
                position,
                zone: field(line, "zoneHostId"),
                completed: mission.completed_objectives.contains(&objective_id),
                objective: None,
            });
            mission.delivery_objective_ids.push(objective_id);
        }
    }

    let mut parsed = missions
        .into_iter()
        .filter(|(id, _mission)| include_ended || !ended.contains(id))
        .filter(|(id, mission)| {
            if include_ended {
                accepted_order.contains(id)
            } else {
                !mission.pickups.is_empty() || !mission.deliveries.is_empty()
            }
        })
        .map(|(id, mission)| {
            let mut pickups = mission.pickups;
            let mut deliveries = mission.deliveries;
            for marker in pickups.iter_mut().chain(&mut deliveries) {
                // Its number changes with every server, so only the name is of use.
                marker.zone = marker
                    .zone
                    .take()
                    .and_then(|id| zone_names.get(&id).cloned());
            }
            for (marker, objective_id) in pickups.iter_mut().zip(&mission.pickup_objective_ids) {
                marker.objective = mission.named_objectives.get(objective_id).cloned();
                marker.completed =
                    !include_ended && mission.completed_objectives.contains(objective_id);
            }
            for (marker, objective_id) in deliveries.iter_mut().zip(&mission.delivery_objective_ids)
            {
                marker.objective = mission.named_objectives.get(objective_id).cloned();
                marker.completed =
                    !include_ended && mission.completed_objectives.contains(objective_id);
            }
            let logged = LoggedMission {
                id: id.clone(),
                definition: mission.definition,
                template: mission.template,
                title: mission.title,
                pickups,
                deliveries,
                objective: mission.objective,
            };
            (id, logged)
        })
        .collect::<HashMap<_, _>>();
    let mut missions = if include_ended {
        accepted_order
            .into_iter()
            .filter_map(|id| parsed.remove(&id))
            .collect::<Vec<_>>()
    } else {
        parsed.into_values().collect::<Vec<_>>()
    };
    if !include_ended {
        missions.sort_by(|left, right| left.id.cmp(&right.id));
    }
    missions
}

pub fn field(line: &str, name: &str) -> Option<String> {
    let (_, rest) = line.split_once(name)?;
    let rest = rest.trim_start();
    let value = rest
        .strip_prefix(':')
        .unwrap_or(rest)
        .trim_start()
        .strip_prefix('[')?;
    let end = value.find(']')?;
    let value = value[..end].trim_matches(['[', ']', ' ']);
    (!value.is_empty()).then(|| value.to_owned())
}

/// Read the number and name of a zone from a line that happens to mention both, as
/// `zone host id = <number> name = <name>`.
pub fn named_zone(line: &str) -> Option<(String, String)> {
    let (_, rest) = line.split_once("zone host id = ")?;
    let mut words = rest.split_whitespace();
    let id = words.next()?;
    let name = (words.next()? == "name" && words.next()? == "=").then(|| words.next())??;
    Some((id.to_owned(), name.to_owned()))
}

fn notification_title(line: &str, prefix: &str) -> Option<String> {
    let quote = line.find('"')?;
    let message = line.get(quote + 1..)?;
    let start = message.find(prefix)? + prefix.len();
    let message = message.get(start..)?;
    let end = message.find('"')?;
    // Notifications end with a colon before the closing quote.
    let title = message[..end]
        .split("<EM4>")
        .next()?
        .trim_matches([':', ' ']);
    (!title.is_empty()).then(|| title.to_owned())
}

fn coordinate(position: &str, axis: char) -> Option<f64> {
    let marker = format!("{axis}:");
    let value = position
        .get(position.find(&marker)? + marker.len()..)?
        .trim_start();
    let end = value
        .find(|character: char| {
            !(character.is_ascii_digit() || matches!(character, '-' | '+' | '.' | 'e' | 'E'))
        })
        .unwrap_or(value.len());
    value[..end].parse().ok()
}

fn position(value: &str) -> Option<[f64; 3]> {
    Some([
        coordinate(value, 'x')?,
        coordinate(value, 'y')?,
        coordinate(value, 'z')?,
    ])
}

/// Read the mission and objective from a completion push message, which the game writes as
/// `mission_id <id> - objective_id <id> - state MISSION_OBJECTIVE_STATE_COMPLETED`.
pub fn completed_objective(line: &str) -> Option<(String, String)> {
    if !line.contains("<ObjectiveUpserted>") && !line.contains("<ObjectiveComplete>") {
        return None;
    }
    let value = |name: &str| {
        let (_, rest) = line.split_once(name)?;
        rest.split_whitespace().next().map(str::to_owned)
    };
    let mission = value(" mission_id ")?;
    let objective = value(" objective_id ")?;
    (value(" state ")? == "MISSION_OBJECTIVE_STATE_COMPLETED").then_some((mission, objective))
}

#[cfg(test)]
mod tests {
    use super::{ended_missions, last_accepted, line_time, parse_lines, parse_lines_with};

    #[test]
    fn collects_multiple_unique_pickups_and_delivery_and_ignores_duplicate_marker() {
        let lines = [
            r#"<SHUDEvent_OnNotification> Added notification "Contract Accepted: Stellar Medium Haul to Ruin Station <EM4>[rank]</EM4>: " [10] to queue. MissionId: [[run-1]], ObjectiveId: []"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], generator name [RedWind_Hauling], contract [HaulCargo_Multi4ToSingle], contractDefinitionId [definition-1], objectiveId [pickup_run-1_0], position [x: 1, y: 2, z: -4200.5]"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], generator name [RedWind_Hauling], contract [HaulCargo_Multi4ToSingle], contractDefinitionId [definition-1], objectiveId [pickup_run-1_0], position [x: 1, y: 2, z: 10]"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], generator name [RedWind_Hauling], contract [HaulCargo_Multi4ToSingle], contractDefinitionId [definition-1], objectiveId [pickup_run-1_1], position [x: 1, y: 2, z: 15]"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], generator name [RedWind_Hauling], contract [HaulCargo_Multi4ToSingle], contractDefinitionId [definition-1], objectiveId [dropoff_run-1_0], position [x: 1, y: 2, z: 9e3]"#,
        ];
        let missions = parse_lines(lines.into_iter());
        assert_eq!(missions.len(), 1);
        assert_eq!(missions[0].id, "run-1");
        assert_eq!(missions[0].title, "Stellar Medium Haul to Ruin Station");
        assert_eq!(missions[0].template, "HaulCargo_Multi4ToSingle");
        assert_eq!(missions[0].pickups[0].position, [1.0, 2.0, -4200.5]);
        assert_eq!(missions[0].pickups[1].position, [1.0, 2.0, 15.0]);
        assert_eq!(missions[0].deliveries[0].position, [1.0, 2.0, 9000.0]);
        assert!(missions[0].pickups.iter().all(|marker| !marker.completed));
    }

    #[test]
    fn filters_ended_contracts_and_non_hauling_markers() {
        let lines = [
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], contract [HaulCargo], objectiveId [pickup_run-1_0], position [x: 1, y: 2, z: 3]"#,
            r#"<EndMission> MissionId[run-1] CompletionType[Abandon]"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-2], contract [Bounty], objectiveId [target_run-2_0], position [x: 1, y: 2, z: 4]"#,
        ];
        assert!(parse_lines(lines.into_iter()).is_empty());
    }

    #[test]
    fn recent_accepted_history_keeps_acceptance_order_and_ended_missions() {
        let lines = [
            r#"<SHUDEvent_OnNotification> Added notification "Contract Accepted: First Haul" [10] to queue. MissionId: [run-1], ObjectiveId: []"#,
            r#"<UpdateNotificationItem> Updated "Contract Accepted: First Haul""#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], contract [HaulCargo], objectiveId [pickup_run-1_0], position [x: 1, y: 2, z: 3]"#,
            r#"<ObjectiveUpserted> Received ObjectiveUpserted push message for: mission_id run-1 - objective_id pickup_run-1_0 - state MISSION_OBJECTIVE_STATE_COMPLETED - created 0 - flags=ShowInLog|"#,
            r#"<EndMission> MissionId[run-1] CompletionType[Complete]"#,
            r#"<SHUDEvent_OnNotification> Added notification "Contract Accepted: Second Haul" [10] to queue. MissionId: [[run-2]], ObjectiveId: []"#,
        ];
        let missions = parse_lines_with(lines.into_iter(), true);
        assert_eq!(
            missions
                .iter()
                .map(|mission| mission.id.as_str())
                .collect::<Vec<_>>(),
            ["run-1", "run-2"]
        );
        assert!(!missions[0].pickups[0].completed);
        assert!(missions[1].pickups.is_empty());
    }

    #[test]
    fn recent_accepted_history_keeps_last_accepted_not_highest_ids() {
        let lines = [
            r#"<SHUDEvent_OnNotification> Added notification "Contract Accepted: Newer" [10] MissionId: [[z-id]], ObjectiveId: []"#,
            r#"<SHUDEvent_OnNotification> Added notification "Contract Accepted: Older" [10] MissionId: [[a-id]], ObjectiveId: []"#,
        ];
        let missions = parse_lines_with(lines.into_iter(), true);
        assert_eq!(missions[0].id, "z-id");
        assert_eq!(missions[1].id, "a-id");
    }

    #[test]
    fn recent_accepted_history_keeps_title_only_acceptances_and_applies_limit() {
        let lines = [
            r#"<SHUDEvent_OnNotification> Added notification "Contract Accepted: First" [10] MissionId: [[run-1]], ObjectiveId: []"#,
            r#"<SHUDEvent_OnNotification> Added notification "Contract Accepted: Unlinked second" [10] to queue."#,
            r#"<SHUDEvent_OnNotification> Added notification "Contract Accepted: Third" [10] to queue."#,
        ];
        let parsed = last_accepted(lines.join("\n").as_bytes(), 2);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].title, "Unlinked second");
        assert_eq!(parsed[1].title, "Third");
        assert_eq!(
            parsed
                .iter()
                .map(|mission| mission.id.as_str())
                .collect::<Vec<_>>(),
            ["accepted-history-1", "accepted-history-2"]
        );
    }

    #[test]
    fn associates_delivery_objective_text_with_contract() {
        let lines = [
            r#"<SHUDEvent_OnNotification> Added notification "New Objective: Deliver 0/13 SCU of Pressurized Ice to HDPC-Cassillo" [10] MissionId: [[run-1]], ObjectiveId: []"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], contract [HaulCargo], objectiveId [dropoff_run-1_0], position [x: 1, y: 2, z: 4]"#,
        ];
        let missions = parse_lines(lines.into_iter());
        assert_eq!(
            missions[0].objective.as_deref(),
            Some("Deliver 0/13 SCU of Pressurized Ice to HDPC-Cassillo")
        );
    }

    #[test]
    fn associates_named_objectives_and_completion_by_exact_mission_objective_id() {
        let lines = [
            r#"<SHUDEvent_OnNotification> Added notification "New Objective: Pick up cargo at A" [10] MissionId: [[run-1]], ObjectiveId: [[pickup_run-1_0]]"#,
            r#"<SHUDEvent_OnNotification> Added notification "New Objective: Deliver cargo to B: " [10] MissionId: [[run-1]], ObjectiveId: [[dropoff_run-1_0]]"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], contract [HaulCargo], objectiveId [pickup_run-1_0], position [x: 1, y: 2, z: 3]"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], contract [HaulCargo], objectiveId [dropoff_run-1_0], position [x: 4, y: 5, z: 6]"#,
            r#"<ObjectiveUpserted> Received ObjectiveUpserted push message for: mission_id run-1 - objective_id pickup_run-1_0 - state MISSION_OBJECTIVE_STATE_COMPLETED - created 0 - flags=ShowInLog|"#,
        ];
        let missions = parse_lines(lines.into_iter());
        assert_eq!(
            missions[0].pickups[0].objective.as_deref(),
            Some("Pick up cargo at A")
        );
        assert_eq!(
            missions[0].deliveries[0].objective.as_deref(),
            Some("Deliver cargo to B")
        );
        assert!(missions[0].pickups[0].completed);
        assert!(!missions[0].deliveries[0].completed);
        assert_eq!(missions[0].objective.as_deref(), Some("Deliver cargo to B"));
    }

    #[test]
    fn only_completed_push_messages_complete_an_objective() {
        let marker = r#"<CLocalMissionPhaseMarker::CreateMarker> Creating objective marker: missionId [run-1], generator name [RedWind_Hauling], contract [HaulCargo], contractDefinitionId[d-1], objectiveId [dropoff_run-1_0], position [x: 1, y: 2, z: 3]"#;
        let completed = |event: &str, state: &str| {
            let update = format!(
                "<2026-12-23T09:47:02.462Z> [Notice] <{event}> Received {event} push message for: mission_id run-1 - objective_id dropoff_run-1_0 - state MISSION_OBJECTIVE_STATE_{state} - created 0 - flags=ShowInLog| [Team_GameServices][Missions]"
            );
            parse_lines([marker, update.as_str()].into_iter())[0].deliveries[0].completed
        };
        assert!(completed("ObjectiveUpserted", "COMPLETED"));
        assert!(completed("ObjectiveComplete", "COMPLETED"));
        assert!(!completed("ObjectiveUpserted", "INPROGRESS"));
        assert!(!completed("ObjectiveUpserted", "FAILED"));
        assert!(!completed("ObjectiveComplete", "WITHDRAWN"));
    }

    #[test]
    fn reports_how_each_contract_ended() {
        let lines = [
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [open], contract [HaulCargo], objectiveId [pickup_open_0], position [x: 1, y: 2, z: 3]"#,
            r#"<2026-12-23T09:47:02.462Z> [Notice] <EndMission> Ending mission for player. MissionId[done] Player[Pilot] PlayerId[1] CompletionType[Complete] Reason[Mission Ended]"#,
            r#"<EndMission> Ending mission for player. MissionId[left] Player[Pilot] PlayerId[1] CompletionType[Abandon] Reason[Player left]"#,
        ];
        let ended: Vec<_> = ended_missions(lines.into_iter())
            .into_iter()
            .map(|mission| (mission.id, mission.outcome, mission.at))
            .collect();
        assert_eq!(
            ended,
            [
                ("done".into(), "Complete".into(), Some(1_798_019_222_462)),
                ("left".into(), "Abandon".into(), None)
            ]
        );
    }

    #[test]
    fn reads_the_time_of_a_line_in_utc() {
        for (time, expected) in [
            ("1970-01-01T00:00:00.000Z", Some(0)),
            ("2024-02-29T12:00:00.5Z", Some(1_709_208_000_500)),
            ("2024-03-01T00:00:00Z", Some(1_709_251_200_000)),
            ("2100-12-31T23:59:59.999Z", Some(4_133_980_799_999)),
            ("2026-13-01T00:00:00.000Z", None),
            ("2026-12-01T24:00:00.000Z", None),
            ("2026-12-01T-1:00:00.000Z", None),
            ("2026-12-01T00:00:00.000é", None),
            ("2026-12-01 00:00:00.000Z", None),
        ] {
            assert_eq!(line_time(&format!("<{time}> [Notice]")), expected, "{time}");
        }
        assert_eq!(line_time("[Notice] <EndMission>"), None);
    }

    #[test]
    fn a_marker_gets_the_name_of_its_zone_wherever_the_log_mentions_it() {
        let marker = |id: &str, zone: &str| {
            format!(
                "<CLocalMissionPhaseMarker::CreateMarker> missionId [m], contract [Haul], contractDefinitionId[d], objectiveId [{id}], zoneHostId [{zone}], position [x: 1.0, y: 2.0, z: 3.0]"
            )
        };
        let lines = [
            marker("pickup_1", "990657906832"),
            marker("pickup_2", "990657906378"),
            "<CEntity::OnOwnerRemoved - unblock removal> Moving zone hosted child id = 1 name = StreamingSOC_elev_util to unblock removal of parent id = 2 name = StreamingSOC_hangar into zone host id = 990657906832 name = jumppoint_pyro_stanton [Team_EntitySystemTech]".to_owned(),
            "into zone host id = 990657906378".to_owned(),
        ];
        let missions = parse_lines(lines.iter().map(String::as_str));
        let zones: Vec<_> = missions[0]
            .pickups
            .iter()
            .map(|marker| marker.zone.as_deref())
            .collect();
        assert_eq!(zones, [Some("jumppoint_pyro_stanton"), None]);
    }
}
