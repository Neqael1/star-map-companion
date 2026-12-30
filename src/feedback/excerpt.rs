//! The lines of the game's log that belong to one contract.
//!
//! A line is never copied. It is written anew from the fields that are known to
//! be about the contract, each of which has to look like what it should be, so
//! that nothing else can get into a report: whatever the game adds to a line
//! later is left out until somebody adds it here. What had to go shows as `…`.
//!
//! The importer has to read the same mission from these lines as from the whole
//! log, or they would be of no use to whoever looks for the mistake.
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
};

use super::{text::is_harmless, words::Words};
use crate::game_log::{completed_objective, field, line_time, named_zone};

const MARKER: &str = "<CLocalMissionPhaseMarker::CreateMarker>";
const NOTIFICATION: &str = "<SHUDEvent_OnNotification>";
const ENDED: &str = "<EndMission>";
const UPDATES: [&str; 2] = ["ObjectiveUpserted", "ObjectiveComplete"];
/// What the game announces about a contract. Everything else may be about the
/// player or somebody else.
const NEWS: [&str; 6] = [
    "Contract Accepted:",
    "New Objective:",
    "Objective Complete:",
    "Contract Complete:",
    "Contract Failed:",
    "Contract Shared:",
];
/// The only reasons that are known to name nobody.
const REASONS: [&str; 2] = ["Mission Ended", "Player left"];
/// How the names of the game's places start. A player's name can be the name of
/// a zone too.
const PLACES: [&str; 13] = [
    "jumppoint_",
    "ooc_",
    "objectcontainer",
    "rs_",
    "ab_",
    "streamingsoc_",
    "spaceport_",
    "newbab_",
    "lorville_",
    "util_",
    "pyro",
    "stanton",
    "nyx",
];

pub const LINES: usize = 400;
/// All lines together, as they are written in a report.
pub const BYTES: usize = 200_000;
const LINE_BYTES: usize = 4_000;
const STATES: [&str; 5] = ["INPROGRESS", "COMPLETED", "WITHDRAWN", "FAILED", "PENDING"];
const OUTCOMES: [&str; 5] = ["Complete", "Fail", "Failed", "Abandon", "Abandoned"];
const FLAGS: [&str; 13] = [
    "ShowInLog",
    "RespectInheritedVisibility",
    "SilentUpdates",
    "Hidden",
    "DisplayMarkerDistance",
    "ShowProgress",
    "AutoAddNewPlayers",
    "HiddenInUI",
    "OverallPhase",
    "IgnoredForInheritedVisibility",
    "MarkerHidden",
    "ParentAnd",
    "AutoComplete",
];

struct Line {
    /// Where it was in the log.
    at: usize,
    text: String,
    /// The importer needs it to read the same mission.
    needed: bool,
}

fn is_token(text: &str) -> bool {
    let known = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    (1..=200).contains(&text.len()) && text.bytes().all(known)
}

/// Writes lines about one contract.
struct Writer<'a> {
    contract: &'a str,
    words: &'a Words,
    /// Whether the contract is about hauling. Others can be about a player.
    is_hauling: bool,
    /// What the zones of its markers are called here. The game's own numbers for
    /// them would tell on which of its servers the player was.
    zones: HashMap<String, usize>,
    /// Whether something was left out because it named a player.
    named: Cell<bool>,
}

/// What the game calls a contract, a mission or an objective: `8-4-4-4-12`.
fn is_guid(text: &str) -> bool {
    let lengths = text.split('-').map(str::len);
    lengths.eq([8, 4, 4, 4, 12]) && text.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit())
}

/// Such as `pickup_<guid>_0`.
fn is_objective(text: &str) -> bool {
    let (kind, id) = text.split_once('_').unwrap_or(("", text));
    let id = id.split_once('_').map_or(id, |(id, number)| {
        let is_number = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        if is_number { id } else { "" }
    });
    matches!(kind, "" | "pickup" | "dropoff" | "phase") && is_guid(id)
}

fn is_state(text: &str) -> bool {
    text.strip_prefix("MISSION_OBJECTIVE_STATE_")
        .is_some_and(|state| STATES.contains(&state))
}

/// Three coordinates.
fn is_position(text: &str) -> bool {
    let mut names = ["x", "y", "z"].iter();
    let is_coordinate = |part: &str| {
        let (name, value) = part.split_once(':').unwrap_or_default();
        names.next() == Some(&name.trim()) && value.trim().parse::<f64>().is_ok_and(f64::is_finite)
    };
    text.len() < 200 && text.split(',').map(is_coordinate).filter(|it| *it).count() == 3
}

impl Writer<'_> {
    /// A field that is a single word. `None` if it names somebody, and `…` for what
    /// isn't one. What `is_known` recognizes can only be the game's own.
    fn token(&self, text: Option<String>, is_known: impl Fn(&str) -> bool) -> Option<String> {
        let text = text.unwrap_or_default();
        if text.is_empty() || (is_token(&text) && is_known(&text)) {
            return Some(text);
        }
        if self.words.names_somebody(&text) {
            self.named.set(true);
            return None;
        }
        Some(if is_token(&text) { text } else { "…".into() })
    }

    fn marker(&mut self, line: &str) -> Option<String> {
        let id = self.contract;
        let contract = self.token(field(line, "contract"), crate::is_hauling_template)?;
        // Nothing depends on it, so it doesn't have to cost the line.
        let definition = field(line, "contractDefinitionId").unwrap_or_default();
        let is_known = is_guid(&definition)
            || is_token(&definition) && !self.words.names_somebody(&definition);
        let definition = if is_known { definition } else { "…".into() };
        let objective = self.token(field(line, "objectiveId"), is_objective)?;
        let maker = field(line, "generator name").unwrap_or_default();
        // The importer doesn't need it, and would take this for another field.
        let is_fine = is_token(&maker) && !maker.contains("ontract");
        let maker = if is_fine && !self.words.names_somebody(&maker) {
            maker
        } else {
            "…".into()
        };
        let position = field(line, "position").filter(|it| is_position(it));
        let position = position.unwrap_or_else(|| "…".into());
        let next = self.zones.len() + 1;
        let zone = field(line, "zoneHostId").map(|zone| *self.zones.entry(zone).or_insert(next));
        let zone = zone.map_or(String::new(), |zone| format!("zoneHostId [{zone}], "));
        Some(format!(
            "{MARKER} Creating objective marker: missionId [{id}], generator name [{maker}], contract [{contract}], contractDefinitionId[{definition}], objectiveId [{objective}], {zone}position [{position}]"
        ))
    }

    /// What the game says in quotes, without the reputation it promises.
    fn news(&self, text: &str) -> Option<String> {
        let (at, kind) = NEWS
            .iter()
            .filter_map(|kind| text.find(kind).map(|at| (at, kind)))
            .min()?;
        if !self.is_hauling {
            return Some(format!("{kind} …"));
        }
        let text = text[at..]
            .split("<EM4>")
            .next()?
            .trim_end_matches([':', ' ']);
        let is_plain = text.len() < LINE_BYTES && text.chars().all(is_harmless);
        if !is_plain {
            return None;
        }
        let (text, is_named) = self.words.without_players(text);
        self.named.set(self.named.get() || is_named);
        Some(text)
    }

    fn objective_of_news(&self, line: &str) -> Option<String> {
        self.token(field(line, "ObjectiveId"), is_objective)
    }

    fn notification(&self, line: &str) -> Option<String> {
        let (_, text) = line.split_once('"')?;
        let text = self.news(text.split_once('"')?.0)?;
        let (id, objective) = (self.contract, self.objective_of_news(line)?);
        Some(format!(
            "{NOTIFICATION} Added notification \"{text}: \" to queue. MissionId: [{id}], ObjectiveId: [{objective}]"
        ))
    }

    fn update(&self, line: &str) -> Option<String> {
        let kind = UPDATES
            .iter()
            .find(|it| line.contains(&format!("<{it}>")))?;
        let value = |name: &str| {
            let (_, rest) = line.split_once(name)?;
            rest.split_whitespace().next().map(str::to_owned)
        };
        let id = self.contract;
        let objective = self.token(value(" objective_id "), is_objective)?;
        let state = self.token(value(" state "), is_state)?;
        let flags = value(" flags=").unwrap_or_default();
        let flags: Vec<_> = flags
            .split('|')
            .filter(|flag| FLAGS.contains(flag))
            .collect();
        let flags = if flags.is_empty() {
            String::new()
        } else {
            format!(" - flags={}|", flags.join("|"))
        };
        Some(format!(
            "<{kind}> Received {kind} push message for: mission_id {id} - objective_id {objective} - state {state}{flags}"
        ))
    }

    fn ending(&self, line: &str) -> Option<String> {
        let id = self.contract;
        let outcome = self.token(field(line, "CompletionType"), |it| OUTCOMES.contains(&it))?;
        let reason = field(line, "Reason").unwrap_or_default();
        let reason = REASONS.iter().find(|it| **it == reason).unwrap_or(&"…");
        Some(format!(
            "{ENDED} Ending mission for player. MissionId[{id}] Player[…] PlayerId[…] CompletionType[{outcome}] Reason[{reason}]"
        ))
    }
}

/// The time that starts a line, exactly as it is there.
fn time_of(line: &str) -> Option<&str> {
    line_time(line)?;
    let time = line.trim_start();
    time.get(..=time.find('>')?)
}

fn dated(line: &str, text: &str) -> String {
    match time_of(line) {
        Some(time) => format!("{time} [Notice] {text}"),
        None => format!("[Notice] {text}"),
    }
}

fn is_update(line: &str) -> bool {
    UPDATES.iter().any(|it| {
        let at = line.find(it);
        at.is_some_and(|at| line[..at].ends_with('<') && line[at + it.len()..].starts_with('>'))
    })
}

fn update_of(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once(" mission_id ")?;
    rest.split_whitespace().next()
}

/// Whether the markers or the news of a contract say that there is cargo in it.
fn is_about_hauling(log: &str, contract: &str) -> bool {
    let has = |text: &str| {
        let text = text.to_ascii_lowercase();
        text.contains("haul") || text.contains("cargo")
    };
    let mut before = "";
    log.lines().any(|line| {
        let previous = std::mem::replace(&mut before, line);
        if !line.contains(contract) {
            return false;
        }
        if line.contains(MARKER) {
            let objective = field(line, "objectiveId").unwrap_or_default();
            return is_stop(&objective) || has(&field(line, "contract").unwrap_or_default());
        }
        let is_news = line.contains(NOTIFICATION);
        let news = if is_news { line } else { previous };
        news.contains(NOTIFICATION) && news.split_once('"').is_some_and(|(_, text)| has(text))
    })
}

fn is_stop(objective: &str) -> bool {
    objective.starts_with("pickup_") || objective.starts_with("dropoff_")
}

/// What a report has of the log.
#[derive(Default)]
pub struct Excerpt {
    pub lines: Vec<String>,
    /// There were more than a report can have.
    pub is_cut: bool,
    /// Something was left out because it named a player.
    pub is_named: bool,
}

/// The lines about `contract` in `log`, without anything about a player.
pub fn excerpt(log: &str, contract: &str, words: &Words) -> Excerpt {
    if !is_guid(contract) && (!is_token(contract) || words.names_somebody(contract)) {
        return Excerpt::default();
    }
    let mut writer = Writer {
        contract,
        words,
        is_hauling: is_about_hauling(log, contract),
        zones: HashMap::new(),
        named: Cell::new(false),
    };
    let mut lines: Vec<Line> = Vec::new();
    let mut stops = HashSet::new();
    let mut finished = HashSet::new();
    let mut has_ended = false;
    // Where the last word is what counts.
    let mut last: HashMap<String, usize> = HashMap::new();
    let mut before = "";
    for (at, line) in log.lines().enumerate() {
        let previous = std::mem::replace(&mut before, line);
        if !line.contains(contract) {
            continue;
        }
        let is_ours = |name: &str| field(line, name).as_deref() == Some(contract);
        let mut keep = |text: Option<String>, needed: bool| {
            let text = text.map(|text| dated(line, &text));
            let text = text.filter(|text| text.len() < LINE_BYTES);
            if let Some(text) = text {
                lines.push(Line { at, text, needed });
                return Some(lines.len() - 1);
            }
            None
        };
        if line.contains(MARKER) && is_ours("missionId") {
            let objective = field(line, "objectiveId").unwrap_or_default();
            let is_stop = is_stop(&objective);
            let has_place = field(line, "position").is_some();
            keep(
                writer.marker(line),
                is_stop && has_place && stops.insert(objective),
            );
        } else if line.contains(NOTIFICATION) && is_ours("MissionId") {
            let quoted = line.split('"').nth(1).unwrap_or_default();
            let kept = keep(writer.notification(line), false);
            let Some(kept) = kept else {
                continue;
            };
            if quoted.contains(NEWS[0]) {
                last.insert("accepted".into(), kept);
            }
            if quoted.contains(NEWS[1]) {
                last.insert("objective".into(), kept);
                let objective = field(line, "ObjectiveId").unwrap_or_default();
                last.insert(format!("objective {objective}"), kept);
            }
        } else if is_update(line) && update_of(line) == Some(contract) {
            let done = completed_objective(line);
            keep(
                writer.update(line),
                done.is_some_and(|(_, objective)| finished.insert(objective)),
            );
        } else if line.contains(ENDED) && is_ours("MissionId") {
            let is_first = !std::mem::replace(&mut has_ended, true);
            keep(writer.ending(line), is_first);
        } else if previous.contains(NOTIFICATION) && is_ours("MissionId") {
            // A long title takes two lines, and the importer doesn't know that.
            let first = previous.split_once('"').map(|(_, text)| text);
            let first = first.filter(|text| !text.contains('"'));
            if let Some(text) = first.and_then(|text| writer.news(text))
                && let Some((rest, _)) = line.split_once('"')
                && let Some(objective) = writer.objective_of_news(line)
            {
                let time = time_of(line).unwrap_or_default();
                let rest = rest.trim_start().strip_prefix(time).unwrap_or(rest).trim();
                let rest = if rest == ":" { ":" } else { "…" };
                let head = format!("{NOTIFICATION} Added notification \"{text}");
                lines.push(Line {
                    at: at - 1,
                    text: dated(previous, &head),
                    needed: false,
                });
                let end = format!(
                    "{time} {rest} \" to queue. MissionId: [{contract}], ObjectiveId: [{objective}]"
                );
                lines.push(Line {
                    at,
                    text: end.trim_start().to_owned(),
                    needed: false,
                });
            }
        }
    }
    for kept in last.into_values() {
        lines[kept].needed = true;
    }
    lines.extend(zone_names(log, &writer));
    let (lines, is_cut) = within_limits(lines);
    Excerpt {
        lines,
        is_cut,
        is_named: writer.named.get(),
    }
}

/// Such as `pyro3`, `P3_L1` or `jumppoint_pyro_stanton`.
fn is_orbit(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let is_system = |name: &str| matches!(name, "pyro" | "stanton" | "nyx");
    let body = lower.trim_end_matches(|c: char| c.is_ascii_digit());
    let jump = lower.strip_prefix("jumppoint_");
    is_system(body)
        || matches!(lower.as_bytes(), [b'p', planet, b'_', b'l', point]
            if planet.is_ascii_digit() && point.is_ascii_digit())
        || jump
            .and_then(|it| it.split_once('_'))
            .is_some_and(|(from, to)| is_system(from) && is_system(to))
}

/// Whether this is what the game calls a place.
fn is_place(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_token(name) && (is_orbit(name) || PLACES.iter().any(|it| lower.starts_with(it)))
}

/// The game mentions the names of zones anywhere, among names of other things.
fn zone_names(log: &str, writer: &Writer) -> Vec<Line> {
    if writer.zones.is_empty() {
        return Vec::new();
    }
    let mut named = HashMap::new();
    for (at, line) in log.lines().enumerate() {
        if let Some((id, name)) = named_zone(line)
            && let Some(zone) = writer.zones.get(&id)
        {
            named.insert(*zone, (at, line, name));
        }
    }
    let known = named.into_iter().filter(|(_, (_, _, name))| {
        if !is_place(name) {
            return false;
        }
        // The names of systems and what orbits there are known for certain.
        let is_named = !is_orbit(name) && writer.words.names_somebody(name);
        writer.named.set(writer.named.get() || is_named);
        !is_named
    });
    let lines = known.map(|(zone, (at, line, name))| Line {
        at,
        text: dated(line, &format!("zone host id = {zone} name = {name}")),
        needed: true,
    });
    lines.collect()
}

/// In their order, and the needed ones first if there isn't room for all.
fn within_limits(mut lines: Vec<Line>) -> (Vec<String>, bool) {
    let all = lines.len();
    lines.sort_by_key(|line| (!line.needed, line.at));
    let mut room = BYTES;
    let mut kept: Vec<Line> = Vec::new();
    for line in lines {
        // With its quotes, a comma and what JSON puts before other quotes.
        let length = line.text.len() + 3 + line.text.matches(['"', '\\']).count();
        if kept.len() == LINES || length > room {
            break;
        }
        room -= length;
        kept.push(line);
    }
    kept.sort_by_key(|line| line.at);
    let is_cut = kept.len() < all;
    (kept.into_iter().map(|line| line.text).collect(), is_cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_log::{ended_missions, parse_lines_with, read_contract};

    const ID: &str = "11111111-2222-4333-8444-555555555555";
    const OTHER: &str = "99999999-2222-4333-8444-555555555555";

    fn time(second: usize) -> String {
        format!("<2026-01-02T03:{:02}:{:02}.678Z>", second / 60, second % 60)
    }

    fn marker(id: &str, objective: &str, zone: u64, x: f64) -> String {
        format!(
            "{} [Notice] {MARKER} Creating objective marker: missionId [{id}], generator name [Some_Hauling], contract [HaulCargo_AToB_Pyro], contractDefinitionId[{id}], objectiveId [{objective}], markerEntityId [700000000123], zoneHostId [{zone}], position [x: {x}, y: 2.500000, z: -3.000000] [Team_MissionFeatures][Missions]",
            time(1)
        )
    }

    fn news(id: &str, text: &str, objective: &str) -> String {
        format!(
            "{} [Notice] {NOTIFICATION} Added notification \"{text}: \" [7] to queue. New queue size: 1, MissionId: [{id}], ObjectiveId: [{objective}] [Team_CoreGameplayFeatures][Missions][Comms]",
            time(2)
        )
    }

    fn update(kind: &str, id: &str, objective: &str, state: &str) -> String {
        format!(
            "{} [Notice] <{kind}> Received {kind} push message for: mission_id {id} - objective_id {objective} - state MISSION_OBJECTIVE_STATE_{state} - created 1767323045 - flags=ShowInLog|ShowProgress| [Team_GameServices][Missions]",
            time(3)
        )
    }

    fn ending(id: &str, reason: &str) -> String {
        format!(
            "{} [Notice] {ENDED} Ending mission for player. MissionId[{id}] Player[Test_Pilot] PlayerId[200000000001] CompletionType[Complete] Reason[{reason}] [Team_MissionFeatures][Missions]",
            time(4)
        )
    }

    /// A log in the form of the game's, with players in every place they have
    /// been seen in lines about contracts.
    fn log() -> Vec<String> {
        let pickup = format!("pickup_{ID}_0");
        let delivery = format!("dropoff_{ID}_0");
        let bank = |what: &str| {
            format!(
                "{} [Notice] <CObjectiveMarkerComponent::X> MissionObjectiveMarker_1[700000000123] - {what}, missionId[{ID}], objectiveId[{pickup}] [Missions]",
                time(5)
            )
        };
        vec![
            format!(
                "{} [Notice] <Legacy login response> [CIG-net] User Login Success - Handle[Test_Pilot] - Time[1]",
                time(0)
            ),
            format!(
                "{} [Notice] <AccountLoginCharacterStatus_Character> Character: createdAt 1 - updatedAt 2 - geid 200000000001 - accountId 7654321 - name Test_Pilot - state STATE_CURRENT",
                time(0)
            ),
            news(
                ID,
                "Contract Accepted: Junior | <EM3>DIRECT</EM3> Small Haul | A > B <EM4>[50/200 Rep]</EM4>",
                "",
            ),
            news(OTHER, "Contract Accepted: Another Haul", ""),
            marker(ID, &pickup, 990_000_000_001, 1.25),
            marker(ID, &pickup, 990_000_000_001, 9.0),
            marker(
                ID,
                "66666666-2222-4333-8444-555555555555",
                990_000_000_001,
                5.0,
            ),
            marker(ID, &delivery, 990_000_000_002, -9_820_981.550_034),
            marker(OTHER, &format!("pickup_{OTHER}_0"), 990_000_000_002, 4.0),
            news(ID, "New Objective: Deliver 0/9 SCU of Tin to B", &delivery),
            news(ID, "New Objective: Collect Tin from A", &pickup),
            bank(
                "Added to DataBank of Player: Test_Pilot[200000000001] - ZonePos: x: 1, y: 2, z: 3",
            ),
            bank("RemovePlayer - Test_Pilot[200000000001] added to removed player list"),
            format!(
                "{} [Notice] <CommsNotifications> SendCommsNotification +Missions.X - [{ID}] - Mission: [{ID}], Player: Test_Pilot[200000000001] [Missions]",
                time(6)
            ),
            format!(
                "{} [Notice] <PlayerLeft> Received PlayerLeft push message for: mission_id {ID} - player_id 200000000001 [Missions]",
                time(6)
            ),
            format!(
                "{} [Notice] <MissionShared> Received share push message: ownerId[200000000002] - missionId[{ID}] [Missions]",
                time(6)
            ),
            update("ObjectiveUpserted", ID, &pickup, "INPROGRESS"),
            update("ObjectiveUpserted", ID, &pickup, "COMPLETED"),
            update("ObjectiveComplete", ID, &pickup, "COMPLETED"),
            update(
                "ObjectiveUpserted",
                OTHER,
                &format!("pickup_{OTHER}_0"),
                "COMPLETED",
            ),
            format!(
                "{} [Notice] <CEntity::OnOwnerRemoved - unblock removal> Moving zone hosted child id = 200000000002 name = Child_Pilot to unblock removal of parent id = 3 name = Hangar into zone host id = 990000000001 name = jumppoint_pyro_stanton [Team_EntitySystemTech]",
                time(7)
            ),
            format!(
                "{} [Notice] <CEntity::X> into zone host id = 990000000002 name = Zone_Pilot [Team_EntitySystemTech]",
                time(7)
            ),
        ]
    }

    fn words(log: &str) -> Words {
        let mut words = Words::default();
        words.read(log);
        words
    }

    fn of(lines: &[String]) -> Vec<String> {
        let log = lines.join("\n");
        excerpt(&log, ID, &words(&log)).lines
    }

    #[test]
    fn only_what_is_known_about_the_contract_is_in_its_lines() {
        let lines = of(&log());
        let expected = [
            r#"<2026-01-02T03:00:02.678Z> [Notice] <SHUDEvent_OnNotification> Added notification "Contract Accepted: Junior | <EM3>DIRECT</EM3> Small Haul | A > B: " to queue. MissionId: [11111111-2222-4333-8444-555555555555], ObjectiveId: []"#,
            "<2026-01-02T03:00:01.678Z> [Notice] <CLocalMissionPhaseMarker::CreateMarker> Creating objective marker: missionId [11111111-2222-4333-8444-555555555555], generator name [Some_Hauling], contract [HaulCargo_AToB_Pyro], contractDefinitionId[11111111-2222-4333-8444-555555555555], objectiveId [pickup_11111111-2222-4333-8444-555555555555_0], zoneHostId [1], position [x: 1.25, y: 2.500000, z: -3.000000]",
        ];
        assert_eq!(lines[..2], expected);
        assert_eq!(lines.len(), 11, "{lines:#?}");
        assert!(lines[4].contains("zoneHostId [2], position [x: -9820981.550034, "));
        assert_eq!(
            lines[7],
            "<2026-01-02T03:00:03.678Z> [Notice] <ObjectiveUpserted> Received ObjectiveUpserted push message for: mission_id 11111111-2222-4333-8444-555555555555 - objective_id pickup_11111111-2222-4333-8444-555555555555_0 - state MISSION_OBJECTIVE_STATE_INPROGRESS - flags=ShowInLog|ShowProgress|"
        );
        assert_eq!(
            lines[10],
            "<2026-01-02T03:00:07.678Z> [Notice] zone host id = 1 name = jumppoint_pyro_stanton"
        );
        let all = lines.join("\n").to_lowercase();
        for private in [
            "pilot",
            "2000000000",
            "7654321",
            "99000",
            "70000",
            "17673",
            "rep]",
            OTHER,
        ] {
            assert!(!all.contains(private), "{private} in {all}");
        }
    }

    /// What the importer makes of a contract, whether it is open or not.
    fn reading(log: &str) -> String {
        let of = |include_ended| {
            let missions = parse_lines_with(log.lines(), include_ended);
            missions.into_iter().find(|mission| mission.id == ID)
        };
        let ended = ended_missions(log.lines());
        let ended: Vec<_> = ended.into_iter().filter(|it| it.id == ID).collect();
        format!("{:#?}", (of(false), of(true), ended.first()))
    }

    #[test]
    fn the_importer_reads_the_same_from_a_report_as_from_the_log() {
        let mut lines = log();
        for change in 0..3 {
            match change {
                0 => lines.retain(|line| !line.contains("Zone_Pilot")),
                1 => lines.push(ending(ID, "Mission Ended")),
                _ => lines.push(news(ID, "New Objective: Deliver 5/9 SCU of Tin to B", "")),
            }
            let short = of(&lines).join("\n");
            assert!(short.contains("jumppoint"));
            assert_eq!(reading(&short), reading(&lines.join("\n")));
            assert!(read_contract(&short, ID).unwrap().pickups.len() == 1);
        }
    }

    #[test]
    fn an_ended_contract_names_nobody() {
        for (reason, shown) in [
            ("Mission Ended", "Mission Ended"),
            ("Player left", "Player left"),
            ("Abandoned by Someone_Else", "…"),
        ] {
            let lines = of(&[ending(ID, reason)]);
            assert_eq!(
                lines,
                [format!(
                    "{} [Notice] <EndMission> Ending mission for player. MissionId[{ID}] Player[…] PlayerId[…] CompletionType[Complete] Reason[{shown}]",
                    time(4)
                )]
            );
        }
    }

    #[test]
    fn a_known_player_is_in_no_line() {
        let mut lines = log();
        let before = of(&lines).len();
        // What the game writes stays without the name.
        lines.push(news(ID, "New Objective: Meet TEST_PILOT at B", ""));
        lines.push(news(ID, "New Objective: Call 7654321 about cargo", ""));
        let kept = of(&lines);
        assert_eq!(kept.len(), before + 2);
        let kept = kept.join("\n");
        assert!(kept.contains("Meet [name] at B") && kept.contains("Call [number] about"));
        // An ID that names somebody is no use.
        lines.push(marker(ID, "pickup_Test_Pilot", 1, 1.0));
        lines.push(update(
            "ObjectiveUpserted",
            ID,
            "pickup_200000000002",
            "COMPLETED",
        ));
        assert_eq!(of(&lines).join("\n"), kept);
        let log = lines.join("\n");
        assert!(excerpt(&log, ID, &words(&log)).is_named);
    }

    /// Players can have names that the game's own words have in them.
    #[test]
    fn a_player_called_like_a_word_of_the_game_costs_no_lines() {
        let whole = log();
        let expected = of(&whole);
        for name in [
            "Red",
            "Haul",
            "Cargo",
            "Drop",
            "Hauling",
            "Pickup",
            "Dropoff",
            "Stanton",
            "Pyro",
            "Small",
            "Deliver",
            "Direct",
            "Complete",
            "HaulCargo",
            "Mission",
            "AToB",
            "Tin",
            "Junior",
            "ShowProgress",
            "INPROGRESS",
            "pyro",
            "jumppoint",
            "2222",
        ] {
            let mut lines = whole.clone();
            lines.push(format!("{} Player[{name}] PlayerId[2222]", time(8)));
            assert_eq!(of(&lines), expected, "{name}");
        }
        // But one that is a name for certain is found.
        for name in ["Red_Haul", "Zed", "Ann-Lee"] {
            let mut lines = whole.clone();
            lines.push(format!("{} Player[{name}]", time(8)));
            for (text, kept) in [
                (format!("New Objective: Haul for {name}'s crew"), 1),
                (format!("Contract Accepted: {name} | Haul"), 1),
                (format!("Contract Accepted: Haul_{name}_1"), 1),
            ] {
                lines.push(news(ID, &text, ""));
                let short = of(&lines);
                assert_eq!(short.len(), expected.len() + kept);
                assert!(!short.join("\n").contains(name), "{text}");
                lines.pop();
            }
            lines.push(marker(ID, &format!("pickup_{name}_1"), 1, 1.0));
            lines.push(marker(ID, "x", 1, 1.0).replace("Some_Hauling", &format!("{name}_X")));
            assert!(!of(&lines).join("\n").contains(name));
        }
    }

    #[test]
    fn whatever_the_game_adds_to_a_line_is_left_out() {
        let strange = [
            marker(ID, "pickup_1", 5, 1.0).replace("position", "owner [Someone_Else], position"),
            marker(ID, "pickup_2", 5, 1.0).replace("Some_Hauling", "Someone Else's"),
            marker(ID, "pickup_3", 5, 1.0).replace("y: 2.5", "y: Someone_Else"),
            update("ObjectiveUpserted", ID, "o", "COMPLETED")
                .replace("flags=", "flags=Someone_Else"),
            news(ID, "Contract Shared by Someone_Else: Haul", ""),
            news(ID, "New Member Joined Someone_Else", ""),
            ending(ID, "x").replace("Complete]", "Complete by Someone_Else]"),
        ];
        let lines = of(&strange);
        let all = lines.join("\n");
        assert!(!all.contains("Someone"), "{all}");
        assert_eq!(lines.len(), 5, "{all}");
        assert!(all.contains("generator name […]"));
        assert!(all.contains("position […]"));
    }

    #[test]
    fn a_contract_that_is_not_about_hauling_keeps_its_target_to_itself() {
        let bounty = [
            news(ID, "Contract Accepted: Wanted: Someone_Else", ""),
            news(ID, "New Objective: Find Someone_Else", ""),
            marker(ID, "target_1", 5, 1.0).replace("HaulCargo", "Bounty"),
        ];
        let lines = of(&bounty);
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("\"Contract Accepted: …: \""), "{lines:?}");
        assert!(!lines.join("\n").contains("Someone"));
    }

    #[test]
    fn a_title_on_two_lines_shows_that_it_is() {
        let whole = news(ID, "Contract Accepted: Big Haul | to B", "");
        let (first, rest) = whole.split_once(": \"").unwrap();
        let first = first.to_owned();
        let second = format!("{} : \"{rest}", time(2));
        let lines = of(&[first.clone(), second.clone()]);
        assert_eq!(
            lines,
            [
                format!(
                    "{} [Notice] {NOTIFICATION} Added notification \"Contract Accepted: Big Haul | to B",
                    time(2)
                ),
                format!(
                    "{} : \" to queue. MissionId: [{ID}], ObjectiveId: []",
                    time(2)
                ),
            ]
        );
        let other = second.replace(" : \"", " Someone_Else has joined.: \"");
        let lines = of(&[first.clone(), other]);
        assert!(lines[1].contains(" … \" to queue."), "{lines:?}");
        // The line before isn't about a contract.
        let first = first.replace("Contract Accepted: Big Haul", "New Member Joined");
        assert!(of(&[first, second]).is_empty());
    }

    #[test]
    fn what_the_importer_needs_comes_first_when_there_is_too_much() {
        let mut lines = vec![news(ID, "Contract Accepted: Old title of a Haul", "")];
        for at in 0..3_000 {
            lines.push(update(
                "ObjectiveUpserted",
                ID,
                &format!("o_{at}"),
                "INPROGRESS",
            ));
        }
        lines.extend(log());
        let short = of(&lines);
        assert_eq!(short.len(), LINES);
        lines.retain(|line| !line.contains("Zone_Pilot"));
        assert_eq!(reading(&short.join("\n")), reading(&lines.join("\n")));

        let long = "Haul \"".replace('"', "") + &"é".repeat(1_800);
        let many = (0..399).map(|at| news(ID, &format!("New Objective: {long}{at}"), ""));
        let short = of(&many.collect::<Vec<_>>());
        assert!(short.len() < 100);
        assert!(serde_json::to_string(&short).unwrap().len() <= BYTES);
        assert!(short.last().unwrap().contains("398"), "the last one counts");
        let endless = news(
            ID,
            &format!("New Objective: Haul {}", "x".repeat(LINE_BYTES)),
            "",
        );
        assert!(of(&[endless]).is_empty());
    }

    #[test]
    fn strange_logs_do_no_harm() {
        for log in [
            "",
            "\"",
            ID,
            &format!("{NOTIFICATION}\n{ID} MissionId[{ID}]"),
            &format!("{MARKER} missionId [{ID}"),
        ] {
            excerpt(log, ID, &words(log));
        }
        assert!(
            excerpt(&log().join("\n"), "", &Words::default())
                .lines
                .is_empty()
        );
        assert!(
            excerpt(&log().join("\n"), "a b", &Words::default())
                .lines
                .is_empty()
        );
    }

    /// Proves the same for the logs of a real player, if there are any in the
    /// folder that `STAR_MAP_TEST_LOGS` names. Nothing of them is printed.
    #[test]
    fn real_logs_lose_nothing_but_their_players() {
        let Some(folder) = std::env::var_os("STAR_MAP_TEST_LOGS") else {
            return;
        };
        let catalog = crate::Catalog::load().unwrap();
        // These have names that the game's own words have in them too.
        let invented = [
            "Red",
            "Haul",
            "Cargo",
            "Drop",
            "Hauling",
            "Pickup",
            "Dropoff",
            "Deliver",
            "Small",
            "Stanton",
            "Pyro",
            "Station",
            "Direct",
            "Covalex",
            "RedWind",
            "Mission",
            "Complete",
            "Harbor",
            "Beach",
            "Rank",
            "Hidden",
            "AToB",
            "HaulCargo",
            "Solar",
            "Notice",
        ];
        let invented = invented.map(|name| format!("Player[{name}]")).join("\n");
        let (mut logs, mut contracts, mut hauls) = (0, 0, 0);
        for file in std::fs::read_dir(folder).unwrap() {
            let log = std::fs::read(file.unwrap().path()).unwrap();
            let log = String::from_utf8_lossy(&log);
            let mut words = self::words(&log);
            words.add_places(catalog.locations.iter().map(|place| &*place.name));
            let mut both = self::words(&format!("{log}\n{invented}"));
            both.add_places(catalog.locations.iter().map(|place| &*place.name));
            logs += 1;
            for id in parse_lines_with(log.lines(), true)
                .into_iter()
                .chain(parse_lines_with(log.lines(), false))
                .map(|mission| mission.id)
                .filter(|id| !id.starts_with("accepted-history"))
                .collect::<std::collections::BTreeSet<_>>()
            {
                contracts += 1;
                let is_haul = is_about_hauling(&log, &id);
                hauls += u32::from(is_haul);
                let report = excerpt(&log, &id, &words);
                assert!(!report.is_cut);
                assert!(!report.is_named, "contract {contracts} in log {logs}");
                let short = report.lines.join("\n");
                assert!(!words.names_somebody(&short), "log {logs}");
                let others = excerpt(&log, &id, &both);
                assert_eq!(others.lines.len(), report.lines.len());
                assert!(!others.is_named, "contract {contracts} in log {logs}");
                let others = others.lines.join("\n");
                for ended in [false, true] {
                    let of = |log: &str| {
                        let missions = parse_lines_with(log.lines(), ended);
                        missions.into_iter().find(|mission| mission.id == id)
                    };
                    // Of others, only what kind of news there was is told.
                    let whole = of(&log);
                    let is_same = whole == of(&short) && whole == of(&others);
                    assert!(is_same || !is_haul, "contract {contracts} in log {logs}");
                }
                if let Some(out) = std::env::var_os("STAR_MAP_TEST_OUT") {
                    let name = format!("{logs}-{contracts}.txt");
                    std::fs::write(std::path::Path::new(&out).join(name), &short).unwrap();
                }
            }
        }
        println!("{logs} logs, {contracts} contracts, {hauls} about hauling");
    }
}
