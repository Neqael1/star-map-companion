//! What a report may have of the flight plan.
//!
//! This is a list of what is allowed. A field that the page adds to a plan later
//! is left out until somebody adds it here, on purpose. Left out today:
//!
//! - what the player earns: `earnings`, `reward` and `paid`;
//! - the community: `hauls`, `haul`, `kept`, `haulState`, `contract`, `postKey`
//!   and `undone`, and the titles and cargo that other members have written;
//! - `telemetry.key` and `dismissedContract`, which name whoever gave a contract,
//!   and `dismissedHauls` and `boarded`, which only tell what the player did;
//! - `placements`, as the page works out where cargo goes by itself.
//!
//! Unless `SHARED_TELEMETRY` is set, a report also has nothing that comes from
//! the game's telemetry, since it goes to somebody else. The plan mixes that with
//! what the log says and what the player enters, so of a contract that was ever
//! tracked only what the log says as well is kept, and of the start and the ship
//! only what the player has chosen by hand: `chosenStart` and `chosenShip`. What
//! can't be told apart is left out.
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{
    text::{is_harmless, short},
    words::Words,
};
use crate::{Catalog, Location, LoggedHaul, shared_plan::Plan, telemetry::SHARED_TELEMETRY};

const MISSIONS: usize = 200;
const STOPS: usize = 50;
const ENTRIES: usize = 30;
const TITLE: usize = 120;
const OBJECTIVE: usize = 1_000;
const NAME: usize = 80;
/// A plan that is longer than this loses its last missions.
pub const PLAN_BYTES: usize = 150_000;
/// The server takes 128 KB of a mission. Without cargo it is always shorter.
const MISSION_BYTES: usize = 100_000;

const PART_OF_HAUL: &str = "Part of a community haul";
const SOME_CONTRACT: &str = "Tracked game mission";

#[derive(Deserialize)]
struct Ship {
    id: String,
    name: String,
    game_class: Option<String>,
}

#[derive(Deserialize)]
struct Ships {
    ships: Vec<Ship>,
}

static SHIPS: LazyLock<Vec<Ship>> = LazyLock::new(|| {
    let data = include_str!("../../data/cargo-ships.json");
    serde_json::from_str::<Ships>(data).map_or_else(|_| Vec::new(), |data| data.ships)
});

/// A ship of the app's own list, by any of its names. Others can be called
/// whatever their owner likes.
pub fn known_ship(text: &str) -> Option<&'static str> {
    let is = |name: &str| name.eq_ignore_ascii_case(text);
    let ship = SHIPS
        .iter()
        .find(|ship| is(&ship.id) || is(&ship.name) || ship.game_class.as_deref().is_some_and(is));
    ship.map(|ship| &*ship.name)
}

fn is_ship_id(id: &str) -> bool {
    SHIPS.iter().any(|ship| ship.id == id)
}

fn is_plain_id(id: &str) -> bool {
    let known = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    (1..=100).contains(&id.len()) && id.bytes().all(known)
}

fn list(value: &Value, limit: usize) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten().take(limit)
}

/// What the game's log says of a contract.
pub struct Logged {
    title: String,
    places: HashSet<String>,
    texts: Vec<String>,
}

impl From<LoggedHaul> for Logged {
    fn from(haul: LoggedHaul) -> Self {
        let stops = haul.pickups.into_iter().chain(haul.deliveries);
        let (places, texts): (Vec<_>, Vec<_>) =
            stops.map(|stop| (stop.location, stop.objective)).unzip();
        Self {
            title: haul.title,
            places: places.into_iter().flatten().collect(),
            texts: texts
                .into_iter()
                .chain([haul.objective])
                .flatten()
                .collect(),
        }
    }
}

/// How often a mission may be made from another one. More is no real plan.
const ORIGINS: usize = 4;

/// The telemetry that a mission was made with, and the contract it is about. It
/// may only be with the mission that this one is a trip or a part of.
fn tracked<'a>(mission: &'a Value, plan: &'a Plan) -> Option<(&'a Value, Option<&'a str>)> {
    let get = |name: &str, id: &Value| plan.get(name)?.get(id.as_str()?);
    let mut next = Some(mission);
    let mut contract = None;
    for _ in 0..ORIGINS {
        let Some(mission) = next else { break };
        contract = contract.or_else(|| contract_of(mission));
        let telemetry = &mission["telemetry"];
        if telemetry.is_object() {
            return Some((telemetry, contract));
        }
        let mut names = ["haul", "kept"].iter();
        let haul = names.find_map(|name| get("hauls", &mission[*name]["id"]));
        next = get("splits", &mission["part"]["of"]);
        if let Some(haul) = haul {
            contract = contract.or_else(|| haul["log"].as_str());
            if haul["original"].is_object() {
                next = next.or(Some(&haul["original"]));
            } else if haul["tracked"].is_string() {
                return Some((&haul["tracked"], contract));
            }
        }
    }
    None
}

/// The contracts that a report needs the log for, to know what of them it may have.
pub fn tracked_contracts(plan: &Plan) -> HashSet<&str> {
    let missions = plan.get("missions").and_then(Value::as_array);
    let splits = plan.get("splits").and_then(Value::as_object);
    let splits = splits.into_iter().flatten().map(|(_, mission)| mission);
    let missions = missions.into_iter().flatten().chain(splits);
    let contracts = missions.filter_map(|mission| tracked(mission, plan)?.1);
    contracts.collect()
}

/// Whether a text of the game has this name, which it can write with other signs
/// and spaces, as the page also allows.
fn has_name(text: &str, name: &str) -> bool {
    let letters = |text: &str| {
        let mut is_start = true;
        let mut letters = Vec::new();
        for c in text.chars().flat_map(char::to_lowercase) {
            if c.is_alphanumeric() {
                letters.push((c, is_start));
            }
            is_start = !c.is_alphanumeric();
        }
        letters
    };
    let (text, name) = (letters(text), letters(name));
    let is_here = |at: usize| {
        let rest = &text[at..];
        let same = |((a, _), (b, _)): (&(char, bool), &(char, bool))| a == b;
        rest.len() >= name.len()
            && rest[0].1
            && rest.get(name.len()).is_none_or(|next| next.1)
            && rest.iter().zip(&name).all(same)
    };
    !name.is_empty() && (0..text.len()).any(is_here)
}

fn has_number(text: &str, number: f64) -> bool {
    let text = text.replace(',', "");
    let mut numbers = text.split(|c: char| !c.is_ascii_digit() && c != '.');
    numbers.any(|it| it.trim_matches('.').parse() == Ok(number))
}

/// What is known without telemetry of a mission that was made with it.
struct Known<'a> {
    telemetry: &'a Value,
    title: &'a str,
    places: Option<&'a HashSet<String>>,
    texts: Vec<&'a str>,
    /// The places that the player has chosen from those in the log.
    chosen: Vec<&'a str>,
}

impl Known<'_> {
    fn has_place(&self, place: &Location) -> bool {
        let names = || std::iter::once(&place.name).chain(&place.aliases);
        self.places.is_some_and(|it| it.contains(&place.id))
            || self.chosen.contains(&&*place.id)
            || names().any(|name| self.texts.iter().any(|text| has_name(text, name)))
    }

    fn has_commodity(&self, name: &str) -> bool {
        self.texts.iter().any(|text| has_name(text, name))
    }

    /// All of it has to be in one text.
    fn has_cargo(&self, cargo: &Value) -> bool {
        let has = |text: &&str| {
            let numbers = ["amount", "progress"].iter();
            let mut numbers = numbers.filter_map(|name| cargo[*name].as_f64());
            let commodity = cargo["commodity"].as_str();
            commodity.is_none_or(|name| has_name(text, name))
                && numbers.all(|number| has_number(text, number))
        };
        self.texts.iter().any(has)
    }

    /// The player may have added something to a title of the game.
    fn has_title(&self, title: &str) -> bool {
        let same = |a: &str, b: &str| {
            let (a, b) = (a.trim().to_lowercase(), b.trim().to_lowercase());
            !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
        };
        let is_tracked = match self.telemetry.get("title") {
            Some(Value::Null) => false,
            Some(Value::String(tracked)) => same(title, tracked),
            // Earlier versions didn't write down which one it was.
            _ => true,
        };
        !is_tracked || self.title.trim().to_lowercase() == title.trim().to_lowercase()
    }
}

pub struct Cleaner<'a> {
    places: HashMap<&'a str, &'a Location>,
    words: &'a Words,
    plan: &'a Plan,
    /// What the log says of the contracts that were tracked, by their ID.
    logged: &'a HashMap<String, Logged>,
    /// Whether something was left out that comes from telemetry, or may.
    pub is_untracked: bool,
    /// What stands for cargo that another member has written down.
    cargo: HashMap<String, String>,
    /// Whether something was left out because it was too much.
    pub is_cut: bool,
}

/// Fields to be kept if they are there and are what they should be.
struct Fields<'a> {
    from: &'a Value,
    to: Map<String, Value>,
}

impl<'a> Fields<'a> {
    fn of(from: &'a Value) -> Self {
        let to = Map::new();
        Self { from, to }
    }

    fn put(&mut self, name: &str, value: impl Into<Value>) {
        self.to.insert(name.into(), value.into());
    }

    fn flags(&mut self, names: &[&str]) {
        for name in names {
            if let Some(flag) = self.from[*name].as_bool() {
                self.put(name, flag);
            }
        }
    }

    fn numbers(&mut self, names: &[&str]) {
        for name in names {
            let value = &self.from[*name];
            // An amount of cargo can be unknown.
            let is_small = value.as_f64().is_some_and(|it| it.abs() <= 1_000_000.0);
            if is_small || value.is_null() && self.from.get(*name).is_some() {
                self.put(name, value.clone());
            }
        }
    }

    fn id(&mut self, name: &str) {
        if let Some(id) = self.from[name].as_str().filter(|id| is_plain_id(id)) {
            self.put(name, id);
        }
    }

    fn end(self) -> Value {
        Value::Object(self.to)
    }
}

impl<'a> Cleaner<'a> {
    pub fn new(
        catalog: &'a Catalog,
        words: &'a Words,
        plan: &'a Plan,
        logged: &'a HashMap<String, Logged>,
    ) -> Self {
        let places = catalog.locations.iter().map(|place| (&*place.id, place));
        Self {
            places: places.collect(),
            words,
            plan,
            logged,
            is_untracked: false,
            cargo: HashMap::new(),
            is_cut: false,
        }
    }

    fn place(&self, value: &Value) -> Option<String> {
        let place = value.as_str().filter(|id| self.places.contains_key(id));
        place.map(str::to_owned)
    }

    /// One that isn't only known from telemetry.
    fn known_place(&self, value: &Value, known: Option<&Known>) -> Option<String> {
        let place = self.place(value)?;
        let is_known = |known: &Known| known.has_place(self.places[&*place]);
        known.is_none_or(is_known).then_some(place)
    }

    /// `None` if nothing of the mission can be from telemetry.
    fn known(&self, mission: &'a Value) -> Option<Known<'a>> {
        if SHARED_TELEMETRY {
            return None;
        }
        let (telemetry, contract) = tracked(mission, self.plan)?;
        let logged = contract.and_then(|id| self.logged.get(id));
        let log = &mission["log"];
        let texts = logged.into_iter().flat_map(|it| &it.texts);
        let texts = texts.map(|text| &**text).chain(log["objective"].as_str());
        let chosen = log["chosen"].as_object().into_iter().flatten();
        Some(Known {
            telemetry,
            title: logged.map_or("", |it| &it.title),
            places: logged.map(|it| &it.places),
            texts: texts.collect(),
            chosen: chosen.filter_map(|(_, place)| place.as_str()).collect(),
        })
    }

    /// Text that the game has written, not a player.
    fn game_text(&self, value: &Value, limit: usize) -> Option<String> {
        let text = self.words.clean_game(&short(value.as_str()?, 2 * limit));
        Some(short(&text, limit))
    }

    fn text(&self, value: &Value, limit: usize) -> Option<String> {
        let text = self.words.clean(&short(value.as_str()?, 2 * limit));
        Some(short(&text, limit))
    }

    fn commodity(&mut self, value: &Value, is_theirs: bool) -> Value {
        let Some(name) = value.as_str().filter(|_| is_theirs) else {
            return json!(self.game_text(value, NAME));
        };
        let next = self.cargo.len() + 1;
        let stand_in = self.cargo.entry(name.trim().to_lowercase());
        json!(stand_in.or_insert_with(|| format!("Cargo {next}")))
    }

    fn stop(&mut self, stop: &Value, is_theirs: bool, known: Option<&Known>) -> Option<Value> {
        let mut fields = Fields::of(stop);
        fields.put("location", self.known_place(&stop["location"], known)?);
        // What the player has typed in is theirs.
        let is_typed = stop["cargoEdited"] == true;
        let known_cargo = known.filter(|_| !is_typed);
        fields.put("completed", stop["completed"] == true);
        fields.flags(&["loggedComplete", "cargoEdited"]);
        if stop["cargo"].is_array() {
            let cargo = list(&stop["cargo"], ENTRIES);
            let cargo = cargo.filter(|cargo| known_cargo.is_none_or(|it| it.has_cargo(cargo)));
            let cargo = cargo.map(|cargo| {
                let mut entry = Fields::of(cargo);
                entry.put("commodity", self.commodity(&cargo["commodity"], is_theirs));
                entry.numbers(&["amount", "progress"]);
                let unit = cargo["unit"].as_str().filter(|unit| {
                    unit.len() <= 10 && unit.bytes().all(|b| b.is_ascii_alphabetic())
                });
                entry.put("unit", unit);
                entry.end()
            });
            let cargo: Vec<_> = cargo.collect();
            fields.put("cargo", cargo);
        }
        if stop["boxes"].is_array() {
            let boxes = list(&stop["boxes"], ENTRIES).map(|boxes| {
                let mut entry = Fields::of(boxes);
                let commodity = &boxes["commodity"];
                let name = commodity.as_str().unwrap_or_default();
                let is_known = known_cargo.is_none_or(|it| it.has_commodity(name));
                let commodity = if is_known { commodity } else { &Value::Null };
                entry.put("commodity", self.commodity(commodity, is_theirs));
                entry.put("counts", counts(&boxes["counts"]));
                entry.put("delivery", self.known_place(&boxes["delivery"], known));
                entry.end()
            });
            let boxes: Vec<_> = boxes.collect();
            fields.put("boxes", boxes);
        }
        Some(fields.end())
    }

    /// What the app has read of the contract in the game's log.
    fn log(&self, log: &Value, is_tracked: bool) -> Value {
        let mut fields = Fields::of(log);
        fields.id("id");
        fields.flags(&["reviewed"]);
        // Telemetry can have told where a stop is, or that there is one.
        if !is_tracked {
            fields.flags(&["needsReview"]);
            fields.numbers(&[
                "unresolved",
                "unresolvedPickups",
                "unresolvedDeliveries",
                "minimumPickups",
                "minimumDeliveries",
            ]);
        }
        if let Some(objective) = self.game_text(&log["objective"], OBJECTIVE) {
            fields.put("objective", objective);
        }
        fields.id("ended");
        if let Some(chosen) = log["chosen"].as_object() {
            let chosen = chosen.iter().take(STOPS);
            let chosen = chosen.filter(|(key, _)| is_plain_id(key));
            let chosen = chosen.filter_map(|(key, place)| Some((key, self.place(place)?)));
            fields.put(
                "chosen",
                chosen
                    .map(|(key, place)| (key.clone(), json!(place)))
                    .collect::<Map<_, _>>(),
            );
        }
        if log["choices"].is_array() {
            let choices = list(&log["choices"], STOPS).map(|choice| {
                let mut entry = Fields::of(choice);
                entry.id("role");
                entry.id("key");
                let options = list(&choice["options"], STOPS);
                let options: Vec<_> = options.filter_map(|place| self.place(place)).collect();
                entry.put("options", options);
                entry.end()
            });
            let choices: Vec<_> = choices.collect();
            fields.put("choices", choices);
        }
        fields.end()
    }

    /// `is_theirs` if another member may have written it.
    pub fn mission(&mut self, mission: &'a Value, is_theirs: bool) -> Value {
        let mut cleaned = self.whole_mission(mission, is_theirs);
        // Only ever so long if somebody means harm.
        for extra in ["boxes", "cargo"] {
            if cleaned.to_string().len() <= MISSION_BYTES {
                break;
            }
            self.is_cut = true;
            for key in ["pickups", "deliveries"] {
                for stop in cleaned[key].as_array_mut().into_iter().flatten() {
                    if let Some(stop) = stop.as_object_mut() {
                        stop.remove(extra);
                    }
                }
            }
        }
        cleaned
    }

    fn whole_mission(&mut self, mission: &'a Value, is_theirs: bool) -> Value {
        let known = self.known(mission);
        let known = known.as_ref();
        self.is_untracked |= known.is_some();
        let mut fields = Fields::of(mission);
        fields.id("id");
        fields.flags(&["included", "followObjective"]);
        fields.numbers(&["run"]);
        let mut has_stops = false;
        for key in ["pickups", "deliveries"] {
            let stops = list(&mission[key], STOPS);
            let stops = stops.filter_map(|it| self.stop(it, is_theirs, known));
            let stops: Vec<_> = stops.collect();
            has_stops |= !stops.is_empty();
            fields.put(key, stops);
        }
        // From versions that had one stop of each kind.
        for (place, done) in [("pickup", "picked_up"), ("delivery", "delivered")] {
            if let Some(id) = self.known_place(&mission[place], known) {
                fields.put(place, id);
                fields.flags(&[done]);
                has_stops = true;
            }
        }
        let is_open = is_theirs || (!has_stops && !is_hauling(mission));
        let title = mission["title"].as_str().unwrap_or_default();
        let is_tracked = known.is_some_and(|known| !known.has_title(title));
        fields.put(
            "title",
            match self.text(&mission["title"], TITLE) {
                _ if is_theirs => PART_OF_HAUL.into(),
                _ if is_open || is_tracked => SOME_CONTRACT.into(),
                title => title.unwrap_or_default(),
            },
        );
        if mission["part"].is_object() {
            let mut part = Fields::of(&mission["part"]);
            part.id("of");
            part.numbers(&["number", "count"]);
            fields.put("part", part.end());
        }
        if mission["log"].is_object() {
            fields.put("log", self.log(&mission["log"], known.is_some()));
        }
        if SHARED_TELEMETRY && mission["telemetry"].is_object() && !is_open {
            let telemetry = &mission["telemetry"];
            let mut known = Fields::of(telemetry);
            known.flags(&["completed"]);
            known.numbers(&["completed", "total"]);
            known.id("definition");
            for (name, limit) in [("title", TITLE), ("objective", OBJECTIVE)] {
                if let Some(text) = self.game_text(&telemetry[name], limit) {
                    known.put(name, text);
                }
            }
            fields.put("telemetry", known.end());
        }
        fields.end()
    }

    /// The ship of the plan, unless it is only known from telemetry.
    pub fn ship(&mut self) -> Option<&'a str> {
        let ship = self.plan.get("ship")?.as_str()?;
        let ship = Some(ship).filter(|id| is_ship_id(id))?;
        self.is_chosen("chosenShip", ship).then_some(ship)
    }

    /// Whether the player has chosen this by hand. The game can choose it as well.
    fn is_chosen(&mut self, by_hand: &str, id: &str) -> bool {
        let by_hand = self.plan.get(by_hand).and_then(Value::as_str);
        let is_chosen = SHARED_TELEMETRY || by_hand == Some(id);
        self.is_untracked |= !is_chosen;
        is_chosen
    }

    pub fn plan(&mut self) -> Value {
        let plan = self.plan;
        let get = |name: &str| plan.get(name).unwrap_or(&Value::Null);
        let mut cleaned = Map::new();
        let start = self.place(get("start"));
        let start = start.filter(|start| self.is_chosen("chosenStart", start));
        cleaned.insert("start".into(), start.unwrap_or_default().into());
        let end = self.place(get("end")).unwrap_or_default();
        cleaned.insert("end".into(), end.into());
        let ship = self.ship();
        cleaned.insert("ship".into(), ship.unwrap_or_default().into());
        for name in ["followGame", "autoShip"] {
            if let Some(flag) = get(name).as_bool() {
                cleaned.insert(name.into(), flag.into());
            }
        }
        let theirs = Theirs::of(plan);
        let missions = list(get("missions"), MISSIONS).filter(|it| it.is_object());
        let mut missions: Vec<_> = missions
            .map(|mission| self.mission(mission, theirs.has(mission)))
            .collect();
        let splits = get("splits").as_object().into_iter().flatten();
        let splits = splits.filter(|(id, mission)| is_plain_id(id) && mission.is_object());
        let splits: Map<_, _> = splits
            .take(MISSIONS)
            .map(|(id, mission)| (id.clone(), self.mission(mission, theirs.has(mission))))
            .collect();
        cleaned.insert("splits".into(), splits.into());
        cleaned.insert("pins".into(), self.pins(get("pins"), ship, &theirs).into());
        // All of it is only ever this long if somebody means harm.
        let length = |value: &Value| value.to_string().len() + 1;
        let all: usize = missions.iter().map(length).sum();
        for extra in ["pins", "splits"] {
            if all + json!(cleaned).to_string().len() > PLAN_BYTES {
                self.is_cut = true;
                cleaned.insert(extra.into(), json!({}));
            }
        }
        let mut room = PLAN_BYTES.saturating_sub(json!(cleaned).to_string().len() + 20);
        let fitting = missions.iter().take_while(|mission| {
            let left = room.checked_sub(length(mission));
            room = left.unwrap_or(0);
            left.is_some()
        });
        let fitting = fitting.count();
        let given = get("missions").as_array().map_or(0, Vec::len);
        self.is_cut |= fitting < missions.len() || given > MISSIONS;
        missions.truncate(fitting);
        cleaned.insert("missions".into(), missions.into());
        Value::Object(cleaned)
    }

    /// Where the player wants cargo, by ship and by the mission and cargo it is.
    fn pins(&self, pins: &Value, chosen: Option<&str>, theirs: &Theirs) -> Map<String, Value> {
        let missions = self.plan.get("missions").unwrap_or(&Value::Null);
        // These names have a place and cargo in them, and tell which ship it was.
        let is_known = |mission: &&Value| SHARED_TELEMETRY || tracked(mission, self.plan).is_none();
        let own: HashSet<&str> = list(missions, MISSIONS)
            .filter(|mission| !theirs.has(mission))
            .filter(is_known)
            .filter_map(|mission| mission["id"].as_str())
            .collect();
        let ships = pins.as_object().into_iter().flatten();
        let is_known = |ship: &str| SHARED_TELEMETRY || chosen == Some(ship);
        let ships = ships.filter(|(ship, _)| is_ship_id(ship) && is_known(ship));
        let cleaned = ships.map(|(ship, lots)| {
            let lots = lots.as_object().into_iter().flatten().take(MISSIONS);
            let lots = lots.filter(|(lot, _)| {
                // It has the name of the cargo in it.
                let mission = lot.split(':').next().unwrap_or_default();
                own.contains(mission)
                    && lot.len() <= 300
                    && lot.chars().all(is_harmless)
                    && self.words.clean_game(lot) == **lot
            });
            let lots = lots.map(|(lot, bays)| {
                let bays = list(bays, ENTRIES).map(|bay| {
                    let mut entry = Fields::of(bay);
                    entry.id("bay");
                    entry.numbers(&["amount"]);
                    if bay["counts"].is_object() {
                        entry.put("counts", counts(&bay["counts"]));
                    }
                    entry.end()
                });
                (lot.clone(), bays.collect::<Vec<_>>().into())
            });
            (ship.clone(), Value::Object(lots.collect()))
        });
        cleaned.collect()
    }
}

/// How many boxes there are of each size.
fn counts(counts: &Value) -> Value {
    let mut fields = Fields::of(counts);
    if counts.is_object() {
        for size in ["1", "2", "4", "8", "16", "24", "32"] {
            if let Some(count) = counts[size].as_u64().filter(|it| *it <= 1_000_000) {
                fields.put(size, count);
            }
        }
    }
    fields.end()
}

/// Contracts that aren't about hauling can have a player as their target.
fn is_hauling(mission: &Value) -> bool {
    if !mission["telemetry"].is_object() {
        return true;
    }
    let texts = [&mission["title"], &mission["telemetry"]["title"]];
    let objective = &mission["telemetry"]["objective"];
    let has = |text: &Value, words: &[&str]| {
        let text = text.as_str().unwrap_or_default().to_ascii_lowercase();
        words.iter().any(|word| text.contains(word))
    };
    mission["log"].is_object()
        || texts.iter().any(|text| has(text, &["haul", "cargo"]))
        || has(objective, &["scu", "cargo"])
}

/// Which missions of a plan come from hauls of the community.
pub struct Theirs<'a>(HashSet<&'a str>);

impl<'a> Theirs<'a> {
    pub fn of(plan: &'a Plan) -> Self {
        let splits = plan.get("splits").and_then(Value::as_object);
        let splits = splits.into_iter().flatten();
        let theirs = splits.filter(|(_, mission)| is_from_haul(mission));
        Self(theirs.map(|(id, _)| &**id).collect())
    }

    pub fn has(&self, mission: &Value) -> bool {
        let whole = mission["part"]["of"].as_str();
        is_from_haul(mission) || whole.is_some_and(|id| self.0.contains(id))
    }
}

fn is_from_haul(mission: &Value) -> bool {
    ["haul", "kept", "haulState", "contract"]
        .iter()
        .any(|name| !mission[*name].is_null())
}

/// The mission of the plan that a report is about, also if it is only there as
/// trips, and whether it is from a haul.
pub fn find<'a>(plan: &'a Plan, id: &str) -> Option<(&'a Value, bool)> {
    let missions = plan.get("missions").and_then(Value::as_array);
    let mut missions = missions.into_iter().flatten();
    let mission = missions.find(|mission| mission["id"] == id);
    let whole = || plan.get("splits").and_then(|splits| splits.get(id));
    let mission = mission.or_else(whole).filter(|it| it.is_object())?;
    Some((mission, Theirs::of(plan).has(mission)))
}

/// Whether one of the missions of a plan is made from this contract.
pub fn has_contract(plan: &Plan, id: &str) -> bool {
    let missions = plan.get("missions").and_then(Value::as_array);
    let splits = plan.get("splits").and_then(Value::as_object);
    let splits = splits.into_iter().flatten().map(|(_, mission)| mission);
    let mut missions = missions.into_iter().flatten().chain(splits);
    missions.any(|mission| contract_of(mission) == Some(id))
}

/// The game's ID of the contract that a mission is made from.
pub fn contract_of(mission: &Value) -> Option<&str> {
    let id = mission["log"]["id"].as_str();
    // A haul that isn't made from a contract has an ID of its own there.
    let known = || {
        mission["contract"]
            .as_str()
            .filter(|id| !id.starts_with("haul-"))
    };
    id.or_else(known).filter(|id| is_plain_id(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(plan: &Value) -> Value {
        clean_with(plan, &HashMap::new())
    }

    fn clean_with(plan: &Value, logged: &HashMap<String, Logged>) -> Value {
        let catalog = Catalog::load().unwrap();
        let mut words = Words::default();
        words.read("Player[Test_Pilot] PlayerId[200000000001]");
        words.add_community(super::super::words::Community {
            members: vec!["Mira Moon".into()],
            ..Default::default()
        });
        Cleaner::new(&catalog, &words, plan.as_object().unwrap(), logged).plan()
    }

    /// Every field that the page keeps in a plan, and some that it doesn't yet.
    fn plan() -> Value {
        let plan = r#"{
            "start": "everus", "end": "area18", "ship": "avenger-titan",
            "followGame": true, "autoShip": false,
            "chosenStart": "everus", "chosenShip": "avenger-titan",
            "earnings": [{"title": "SECRET", "reward": 1}], "balance": "SECRET",
            "hauls": {"h": "SECRET"}, "dismissedHauls": ["SECRET"],
            "dismissedContract": "SECRET", "boarded": ["SECRET"], "placements": {"SECRET": 1},
            "later": "SECRET",
            "pins": {"avenger-titan": {
                "m1:Tin:everus:0": [{"bay": "main", "amount": 4, "later": "SECRET"},
                    {"bay": "main", "counts": {"1": 2, "SECRET": 3}}],
                "m2:SECRET:everus:0": [{"bay": "main", "amount": 4}],
                "m1:Test_Pilot:everus:0": [{"bay": "main", "amount": 4}]
            }, "SECRET": {}},
            "splits": {"whole": {"id": "whole", "title": "SECRET", "haul": {"id": "h"},
                "pickups": [], "deliveries": []}},
            "missions": [
                {"id": "m1", "title": "Haul for Test_Pilot and Mira Moon", "included": true,
                 "followObjective": true, "run": 2, "reward": 98765, "paid": 98765,
                 "postKey": "SECRET", "undone": ["SECRET"], "later": "SECRET",
                 "part": {"of": "x1", "number": 1, "count": 2, "later": "SECRET"},
                 "pickups": [{"location": "everus", "completed": true, "loggedComplete": true,
                    "cargoEdited": true, "later": "SECRET",
                    "cargo": [{"commodity": "Tin", "amount": 4, "unit": "SCU", "progress": null,
                        "later": "SECRET"}],
                    "boxes": [{"commodity": "Tin", "counts": {"4": 1, "SECRET": 1},
                        "delivery": "area18", "later": "SECRET"}]},
                    {"location": "SECRET", "completed": false}],
                 "deliveries": [{"location": "area18", "completed": false}],
                 "telemetry": {"key": "SECRET", "objective": "Deliver 0/4 SCU", "completed": 0,
                    "total": 4, "definition": "d-1", "title": "Small Haul", "later": "SECRET"},
                 "log": {"id": "c-1", "objective": "Deliver Tin", "reviewed": true,
                    "needsReview": false, "ended": "Complete", "unresolvedPickups": 1,
                    "minimumPickups": 1, "chosen": {"p_0": "everus", "p_1": "SECRET"},
                    "choices": [{"role": "pickup", "key": "p_0",
                        "options": ["everus", "SECRET"], "later": "SECRET"}],
                    "later": "SECRET"}},
                {"id": "m2", "title": "SECRET", "haul": {"server": "SECRET", "id": "h"},
                 "kept": "SECRET", "haulState": "SECRET", "contract": "SECRET",
                 "pickups": [{"location": "everus", "completed": false,
                    "cargo": [{"commodity": "SECRET", "amount": 3, "unit": "SCU"}],
                    "boxes": [{"commodity": "secret", "counts": {"1": 3}}]}],
                 "deliveries": [{"location": "area18", "completed": false,
                    "cargo": [{"commodity": "SECRET two", "amount": 1, "unit": "SCU"}]}]},
                {"id": "m3", "title": "SECRET", "part": {"of": "whole", "number": 1, "count": 2},
                 "pickups": [], "deliveries": []},
                {"id": "m4", "title": "Bounty: SECRET", "pickups": [], "deliveries": [],
                 "telemetry": {"key": "SECRET", "title": "SECRET", "objective": "Find SECRET"}}
            ]
        }"#;
        serde_json::from_str(plan).unwrap()
    }

    #[test]
    fn only_what_is_allowed_of_a_plan_is_kept() {
        // The log says the same as telemetry.
        let logged = logged("", &["everus", "area18"], &["Deliver 0/4 SCU of Tin."]);
        let cleaned = clean_with(&plan(), &logged);
        assert!(
            !cleaned.to_string().to_lowercase().contains("secret"),
            "{cleaned:#}"
        );
        let mut expected = json!({
            "start": "everus", "end": "area18", "ship": "avenger-titan",
            "followGame": true, "autoShip": false,
            "pins": {"avenger-titan": {"m1:Tin:everus:0":
                [{"bay": "main", "amount": 4}, {"bay": "main", "counts": {"1": 2}}]}},
            "splits": {"whole": {"id": "whole", "title": "Part of a community haul",
                "pickups": [], "deliveries": []}},
            "missions": [
                {"id": "m1", "title": "Haul for [name] and [name]", "included": true,
                 "followObjective": true, "run": 2,
                 "part": {"of": "x1", "number": 1, "count": 2},
                 "pickups": [{"location": "everus", "completed": true,
                    "loggedComplete": true, "cargoEdited": true,
                    "cargo": [{"commodity": "Tin", "amount": 4, "unit": "SCU",
                        "progress": null}],
                    "boxes": [{"commodity": "Tin", "counts": {"4": 1},
                        "delivery": "area18"}]}],
                 "deliveries": [{"location": "area18", "completed": false}],
                 "telemetry": {"objective": "Deliver 0/4 SCU", "completed": 0, "total": 4,
                    "definition": "d-1", "title": "Small Haul"},
                 "log": {"id": "c-1", "objective": "Deliver Tin", "reviewed": true,
                    "needsReview": false, "ended": "Complete", "unresolvedPickups": 1,
                    "minimumPickups": 1, "chosen": {"p_0": "everus"},
                    "choices": [{"role": "pickup", "key": "p_0", "options": ["everus"]}]}},
                {"id": "m2", "title": "Part of a community haul",
                 "pickups": [{"location": "everus", "completed": false,
                    "cargo": [{"commodity": "Cargo 1", "amount": 3, "unit": "SCU"}],
                    "boxes": [{"commodity": "Cargo 1", "counts": {"1": 3},
                        "delivery": null}]}],
                 "deliveries": [{"location": "area18", "completed": false,
                    "cargo": [{"commodity": "Cargo 2", "amount": 1, "unit": "SCU"}]}]},
                {"id": "m3", "title": "Part of a community haul",
                 "part": {"of": "whole", "number": 1, "count": 2},
                 "pickups": [], "deliveries": []},
                {"id": "m4", "title": "Tracked game mission", "pickups": [],
                 "deliveries": []},
            ],
        });
        if !SHARED_TELEMETRY {
            expected["pins"]["avenger-titan"] = json!({});
            let mission = expected["missions"][0].as_object_mut().unwrap();
            mission.remove("telemetry");
            let log = mission["log"].as_object_mut().unwrap();
            for name in ["needsReview", "unresolvedPickups", "minimumPickups"] {
                log.remove(name);
            }
        }
        assert_eq!(cleaned, expected);
    }

    fn logged(title: &str, places: &[&str], texts: &[&str]) -> HashMap<String, Logged> {
        let all = |texts: &[&str]| texts.iter().map(|&text| text.to_owned()).collect();
        let logged = Logged {
            title: title.into(),
            places: places.iter().map(|&place| place.to_owned()).collect(),
            texts: all(texts),
        };
        [("c-1".to_owned(), logged)].into()
    }

    /// A contract that is only known from telemetry, with what the player did.
    #[cfg(not(feature = "shared-telemetry"))]
    fn tracked_mission() -> Value {
        json!({"id": "m1", "title": "Small Haul", "included": true, "followObjective": false,
            "pickups": [{"location": "everus", "completed": true,
                "cargo": [{"commodity": "Tin", "amount": 4, "unit": "SCU", "progress": 1}]}],
            "deliveries": [{"location": "area18", "completed": false}],
            "telemetry": {"key": "k", "title": "Small Haul", "definition": "d-1",
                "objective": "Deliver 1/4 SCU of Tin to Area18", "completed": 1, "total": 4}})
    }

    #[cfg(not(feature = "shared-telemetry"))]
    #[test]
    fn nothing_is_left_of_what_only_telemetry_says() {
        let gone = json!({"id": "m1", "title": SOME_CONTRACT, "included": true,
            "followObjective": false, "pickups": [], "deliveries": []});
        let plan = json!({"missions": [tracked_mission()]});
        assert_eq!(clean(&plan)["missions"][0], gone);
        // From a version that had one stop of each kind, or no title there.
        let mut old = tracked_mission();
        old["pickup"] = json!("everus");
        old["telemetry"].as_object_mut().unwrap().remove("title");
        assert_eq!(clean(&json!({"missions": [old]}))["missions"][0], gone);
        // What the player calls it isn't from the game, unless they only added to that.
        for (title, telemetry, kept) in [
            ("My first run", json!("Small Haul"), "My first run"),
            ("My first run", Value::Null, "My first run"),
            ("small haul again", json!("Small Haul"), SOME_CONTRACT),
            ("Small", json!("Small Haul"), SOME_CONTRACT),
        ] {
            let mut mission = tracked_mission();
            mission["title"] = title.into();
            mission["telemetry"]["title"] = telemetry;
            let cleaned = clean(&json!({"missions": [mission]}));
            assert_eq!(cleaned["missions"][0]["title"], kept, "{title}");
        }
    }

    #[cfg(not(feature = "shared-telemetry"))]
    #[test]
    fn a_tracked_contract_keeps_what_the_log_says_too() {
        let mut mission = tracked_mission();
        mission["log"] = json!({"id": "c-1", "objective": "Collect from Rat's Nest."});
        let stop = |place: &str| json!({"location": place, "completed": false});
        mission["pickups"].as_array_mut().unwrap().extend([
            stop("rats-nest"),
            stop("lorville"),
            json!({"location": "orison", "completed": false, "cargoEdited": true,
                "cargo": [{"commodity": "Gold", "amount": 9}],
                "boxes": [{"commodity": "Gold", "counts": {"1": 9}, "delivery": "area18"}]}),
        ]);
        mission["log"]["chosen"] = json!({"pickup1": "lorville"});
        let ask = |title: &str, places: &[&str], texts: &[&str]| {
            let logged = logged(title, places, texts);
            clean_with(&json!({"missions": [mission]}), &logged)["missions"][0].take()
        };
        let places = |stops: &Value| {
            let stops = stops.as_array().unwrap().iter();
            stops
                .map(|stop| stop["location"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };

        let bare = ask("Another", &[], &[]);
        assert_eq!(bare["title"], SOME_CONTRACT);
        assert_eq!(places(&bare["pickups"]), ["rats-nest", "lorville"]);
        assert_eq!(bare["deliveries"], json!([]));

        let known = ask(
            "Small Haul",
            &["everus", "orison"],
            &["Take 1/5 SCU of Tin to AREA 18"],
        );
        assert_eq!(known["title"], "Small Haul");
        assert_eq!(
            places(&known["pickups"]),
            ["everus", "rats-nest", "lorville", "orison"]
        );
        assert_eq!(places(&known["deliveries"]), ["area18"]);
        assert_eq!(known["pickups"][0]["cargo"], json!([]), "another amount");
        assert_eq!(known["pickups"][3]["cargo"][0]["commodity"], "Gold");
        assert_eq!(known["pickups"][3]["boxes"][0]["delivery"], "area18");

        let same = ask("Small Haul", &["everus"], &["Take 1/4 SCU of Tin"]);
        assert_eq!(
            same["pickups"][0]["cargo"],
            tracked_mission()["pickups"][0]["cargo"]
        );
        let other = ask("Small Haul", &["everus"], &["Take 0/4 SCU of Tin"]);
        assert_eq!(other["pickups"][0]["cargo"], json!([]), "another count");
        let other = ask("Small Haul", &["everus"], &["Take 1/4 SCU of Tinder"]);
        assert_eq!(other["pickups"][0]["cargo"], json!([]), "another cargo");
    }

    #[cfg(not(feature = "shared-telemetry"))]
    #[test]
    fn boxes_name_no_cargo_or_place_that_only_telemetry_knows() {
        let mut mission = tracked_mission();
        mission["log"] = json!({"id": "c-1"});
        mission["pickups"][0]["boxes"] =
            json!([{"commodity": "Tin", "counts": {"4": 1}, "delivery": "area18"}]);
        let plan = json!({"missions": [mission]});
        let cleaned = clean_with(&plan, &logged("", &["everus"], &[]));
        let boxes = &cleaned["missions"][0]["pickups"][0]["boxes"][0];
        let bare = json!({"commodity": null, "counts": {"4": 1}, "delivery": null});
        assert_eq!(*boxes, bare);
        let cleaned = clean_with(&plan, &logged("", &["everus", "area18"], &["Tin"]));
        let boxes = &cleaned["missions"][0]["pickups"][0]["boxes"][0];
        assert_eq!(*boxes, plan["missions"][0]["pickups"][0]["boxes"][0]);
    }

    #[cfg(not(feature = "shared-telemetry"))]
    #[test]
    fn trips_and_parts_of_a_tracked_contract_tell_no_more_than_that() {
        let mut trip = tracked_mission();
        let entries = trip.as_object_mut().unwrap();
        entries.remove("telemetry");
        entries.insert("title".into(), "Small Haul (trip 1 of 2)".into());
        let part = |name: &str, value: Value| {
            let mut mission = trip.clone();
            mission[name] = value;
            mission
        };
        let plan = json!({
            "chosenShip": "avenger-titan", "ship": "avenger-titan",
            "pins": {"avenger-titan": {"m1:Tin:everus:0": []}},
            "splits": {"whole": tracked_mission(), "of-haul": part("haul", json!({"id": "h1"}))},
            "hauls": {"h1": {"original": tracked_mission()}, "h2": {"tracked": "k"}, "h3": {}},
            "missions": [
                part("part", json!({"of": "whole", "number": 1, "count": 2})),
                part("haul", json!({"id": "h1"})),
                part("kept", json!({"id": "h2"})),
                part("part", json!({"of": "of-haul", "number": 1, "count": 2})),
                part("haul", json!({"id": "h3"})),
            ],
        });
        let cleaned = clean(&plan);
        for at in 0..4 {
            let mission = &cleaned["missions"][at];
            let stops = (&mission["pickups"], &mission["deliveries"]);
            assert_eq!(stops, (&json!([]), &json!([])), "{at}");
            assert!(!mission["title"].as_str().unwrap().contains("Small"));
        }
        assert_eq!(cleaned["missions"][4]["pickups"][0]["location"], "everus");
        assert_eq!(cleaned["pins"], json!({"avenger-titan": {}}));
        // One that leads back to itself has no end.
        let mut endless = trip.clone();
        endless["part"] = json!({"of": "a"});
        clean(&json!({"missions": [endless], "splits": {"a": endless}}));
    }

    #[cfg(not(feature = "shared-telemetry"))]
    #[test]
    fn the_start_and_the_ship_are_kept_if_the_player_chose_them() {
        let pins = json!({"avenger-titan": {}, "hammerhead": {}});
        let ask = |start: Value, ship: Value| {
            let plan = json!({"start": "everus", "end": "area18", "ship": "avenger-titan",
                "followGame": false, "autoShip": false, "pins": pins,
                "chosenStart": start, "chosenShip": ship});
            let cleaned = clean(&plan);
            assert_eq!(cleaned["end"], "area18");
            let ships: Vec<_> = cleaned["pins"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            let get = |name: &str| cleaned[name].as_str().unwrap().to_owned();
            (get("start"), get("ship"), ships)
        };
        let chosen = ask(json!("everus"), json!("avenger-titan"));
        let ship = "avenger-titan".to_owned();
        assert_eq!(chosen, ("everus".into(), ship.clone(), vec![ship]));
        let nothing = (String::new(), String::new(), Vec::new());
        assert_eq!(ask(Value::Null, Value::Null), nothing);
        assert_eq!(ask(json!("area18"), json!("hammerhead")), nothing);
    }

    #[test]
    fn names_are_found_however_the_game_writes_them() {
        for (text, name, is_there) in [
            ("Deliver to Area 18.", "Area18", true),
            ("Rat’s Nest", "Rat's Nest", true),
            ("deliver to AREA18", "Area18", true),
            ("Area181", "Area18", false),
            ("Bigarea18", "Area18", false),
            ("Area", "Area18", false),
            ("", "Area18", false),
            ("Area18", "", false),
        ] {
            assert_eq!(has_name(text, name), is_there, "{text} {name}");
        }
        assert!(has_number("0/1,200 SCU.", 1_200.0) && has_number("0/4.", 4.0));
        assert!(!has_number("0/14 SCU", 4.0) && !has_number("", 0.0));
    }

    #[test]
    fn a_plan_that_is_no_plan_does_no_harm() {
        for value in [
            json!(null),
            json!(7),
            json!("x"),
            json!([1, "x", null, {}]),
            json!({"a": 1}),
        ] {
            let stop =
                json!({"location": value, "cargo": value, "boxes": value, "completed": value});
            let entries = json!({"location": "everus", "cargo": [value, {"commodity": value,
                "amount": value, "unit": value}], "boxes": [value, {"counts": value}]});
            let mission = json!({"id": value, "title": value, "pickups": [stop, entries],
                "deliveries": value, "part": value, "log": value, "telemetry": value});
            let plan = json!({"start": value, "ship": value, "splits": value, "pins": value,
                "missions": [value, mission]});
            assert!(clean(&plan)["missions"].is_array());
            clean(
                &json!({"missions": value, "splits": {"a": value, "b": mission},
                "pins": {"avenger-titan": value}}),
            );
        }
    }

    #[test]
    fn a_plan_that_is_too_long_loses_its_last_missions() {
        let mission = |at: usize| {
            json!({"id": format!("m{at}"), "title": "x".repeat(300),
            "pickups": (0..60).map(|_| json!({"location": "everus", "completed": false,
                "cargo": [{"commodity": "é".repeat(100), "amount": 1}]})).collect::<Vec<_>>(),
            "deliveries": []})
        };
        let missions: Vec<_> = (0..250).map(mission).collect();
        let cleaned = clean(&json!({"start": "everus", "missions": missions,
            "splits": {"x": mission(1)}}));
        let length = cleaned.to_string().len();
        assert!((PLAN_BYTES / 2..=PLAN_BYTES).contains(&length), "{length}");
        assert_eq!(cleaned["missions"][0]["id"], "m0");
        assert_eq!(
            cleaned["missions"][0]["pickups"].as_array().unwrap().len(),
            STOPS
        );
        assert_eq!(cleaned["splits"], json!({}));
    }

    #[test]
    fn a_mission_is_found_with_the_contract_it_is_made_from() {
        let mut plan = plan();
        plan["missions"][1]["contract"] = json!("haul-7");
        plan["splits"]["x2"] = json!({"id": "x2", "contract": "c-9"});
        let plan = plan.as_object().unwrap();
        let of = |id: &str| find(plan, id).map(|(it, theirs)| (contract_of(it), theirs));
        assert_eq!(of("m1"), Some((Some("c-1"), false)));
        assert_eq!(of("m2"), Some((None, true)));
        assert_eq!(of("m3"), Some((None, true)));
        assert_eq!(of("x2"), Some((Some("c-9"), true)));
        assert_eq!(of("nobody"), None);
        assert_eq!(
            known_ship("AEGS_Avenger_Titan"),
            Some("Aegis Avenger Titan")
        );
        assert_eq!(
            known_ship("aegis avenger titan"),
            Some("Aegis Avenger Titan")
        );
        assert_eq!(known_ship("Mira's boat"), None);
    }
}
