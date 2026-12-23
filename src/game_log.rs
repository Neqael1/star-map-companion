use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    env,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

const MAX_LOG_BYTES: u64 = 12 * 1024 * 1024;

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
    pub completed: bool,
    pub objective: Option<String>,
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

pub fn read_hauling() -> Result<Vec<LoggedMission>, String> {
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

    let text = String::from_utf8_lossy(&contents);
    Ok(parse_lines(text.lines()))
}

pub(crate) fn default_log_path() -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        let program_files = env::var_os("ProgramFiles").ok_or_else(|| {
            "Enter your Star Citizen installation path to find Game.log.".to_owned()
        })?;
        return Ok(
            PathBuf::from(program_files).join("Roberts Space Industries/StarCitizen/LIVE/Game.log")
        );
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

fn parse_lines<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<LoggedMission> {
    let mut missions = HashMap::<String, MissionBuilder>::new();
    let mut ended = HashSet::new();

    for line in lines {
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
        let is_completion_event = line.contains("ObjectiveCompleted")
            || line.contains("ObjectiveComplete")
            || (line.contains("ObjectiveUpserted") && explicitly_completed(line));
        if is_completion_event
            && let Some(id) = field(line, "missionId").or_else(|| field(line, "MissionId"))
            && let Some(objective_id) =
                field(line, "objectiveId").or_else(|| field(line, "ObjectiveId"))
            && !objective_id.is_empty()
        {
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
                completed: mission.completed_objectives.contains(&objective_id),
                objective: None,
            });
            mission.pickup_objective_ids.push(objective_id);
        } else {
            mission.deliveries.push(Marker {
                position,
                completed: mission.completed_objectives.contains(&objective_id),
                objective: None,
            });
            mission.delivery_objective_ids.push(objective_id);
        }
    }

    let mut missions: Vec<_> = missions
        .into_iter()
        .filter(|(id, mission)| {
            !ended.contains(id) && (!mission.pickups.is_empty() || !mission.deliveries.is_empty())
        })
        .map(|(id, mission)| {
            let mut pickups = mission.pickups;
            let mut deliveries = mission.deliveries;
            for (marker, objective_id) in pickups.iter_mut().zip(&mission.pickup_objective_ids) {
                marker.objective = mission.named_objectives.get(objective_id).cloned();
                marker.completed = mission.completed_objectives.contains(objective_id);
            }
            for (marker, objective_id) in deliveries.iter_mut().zip(&mission.delivery_objective_ids)
            {
                marker.objective = mission.named_objectives.get(objective_id).cloned();
                marker.completed = mission.completed_objectives.contains(objective_id);
            }
            LoggedMission {
                id,
                definition: mission.definition,
                template: mission.template,
                title: mission.title,
                pickups,
                deliveries,
                objective: mission.objective,
            }
        })
        .collect();
    missions.sort_by(|left, right| left.id.cmp(&right.id));
    missions
}

fn field(line: &str, name: &str) -> Option<String> {
    let rest = line.get(line.find(name)? + name.len()..)?;
    let value = rest.get(rest.find('[')? + 1..)?;
    let end = value.find(']')?;
    let value = value[..end].trim_matches(['[', ']', ' ']);
    (!value.is_empty()).then(|| value.to_owned())
}

fn notification_title(line: &str, prefix: &str) -> Option<String> {
    let quote = line.find('"')?;
    let message = line.get(quote + 1..)?;
    let start = message.find(prefix)? + prefix.len();
    let message = message.get(start..)?;
    let end = message.find('"')?;
    let title = message[..end].split("<EM4>").next()?.trim();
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

fn explicitly_completed(line: &str) -> bool {
    ["completed", "isCompleted", "isComplete"]
        .iter()
        .filter_map(|name| field(line, name))
        .any(|value| matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::parse_lines;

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
            r#"<SHUDEvent_OnNotification> Added notification "New Objective: Deliver cargo to B" [10] MissionId: [[run-1]], ObjectiveId: [[dropoff_run-1_0]]"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], contract [HaulCargo], objectiveId [pickup_run-1_0], position [x: 1, y: 2, z: 3]"#,
            r#"<CLocalMissionPhaseMarker::CreateMarker> missionId [run-1], contract [HaulCargo], objectiveId [dropoff_run-1_0], position [x: 4, y: 5, z: 6]"#,
            r#"<ObjectiveCompleted> missionId [run-1], objectiveId [pickup_run-1_0]"#,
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
}
