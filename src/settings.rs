use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    env,
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use crate::shared_plan::{Claim, Progress};

const CHANNELS: [&str; 4] = ["LIVE", "PTU", "EPTU", "TECH-PREVIEW"];
/// Under this name, versions before 0.14 kept that the party may see the ship and
/// the place. Then nobody could share them for a while, so it doesn't count any
/// more: whoever wants to has to say so again.
const OLD_CONSENT: &str = "shares_as";
const NO_FOLDER: &str = "Could not find the user settings folder.";
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

/// Every field has a default, so a file from any earlier version stays readable.
#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Settings {
    game_log: Option<PathBuf>,
    auto_update: bool,
    /// For which account of which community the player's party may see their ship
    /// and where they are, in a form that doesn't tell which one it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    shares_place_as: Option<String>,
    /// The same for how they and their ship are doing.
    #[serde(skip_serializing_if = "Option::is_none")]
    shares_vitals_as: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    community: Option<Community>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    haul_progress: Vec<HaulProgress>,
    /// Kept as found, so going back a version does not lose newer settings.
    #[serde(flatten)]
    other: serde_json::Map<String, serde_json::Value>,
}

/// Which stops of a claimed part of a haul were finished in the plan when that
/// was last settled with the community server. What differs from it since is the
/// player's doing, and what the server says otherwise isn't.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct HaulProgress {
    #[serde(flatten)]
    pub claim: Claim,
    /// Of the plan at that time.
    pub revision: u64,
    /// Of the server at that time. If it has another one, it was restored from a
    /// backup and may have lost all of this.
    #[serde(default)]
    pub epoch: String,
    #[serde(flatten)]
    pub done: Places,
    /// Where something else has been sent since, and may have got there or not.
    #[serde(default)]
    pub sending: Places,
    /// Where the plan had a finished stop once, but hasn't any more. The server
    /// may be restored to when it was.
    #[serde(default, skip_serializing_if = "Places::is_empty")]
    pub undone: Places,
    /// What still has to be sent although the mission isn't in the plan any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Progress>,
}

/// Some of the stops of a part.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Places {
    pub pickups: BTreeSet<String>,
    pub deliveries: BTreeSet<String>,
}

impl Places {
    pub fn is_empty(&self) -> bool {
        self.pickups.is_empty() && self.deliveries.is_empty()
    }
}

/// The community server the player used last. Its key is never kept here.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Community {
    pub address: String,
    pub name: String,
    /// Only while the system keyring holds a sign-in, so that nobody else is
    /// asked to unlock it.
    pub account: Option<Account>,
}

/// An account as the community server describes it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub role: String,
    /// The rank's name. Owners have none to show.
    pub rank: Option<String>,
    /// `None` if the server knows no ranks, as in files from 0.7.0.
    pub permissions: Option<Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            game_log: None,
            auto_update: true,
            shares_place_as: None,
            shares_vitals_as: None,
            community: None,
            haul_progress: Vec::new(),
            other: serde_json::Map::new(),
        }
    }
}

#[derive(Serialize)]
pub struct GameInstallStatus {
    configured_path: Option<String>,
    log_path: Option<String>,
    source: &'static str,
    error: Option<String>,
}

#[derive(Debug)]
pub enum GameInstallError {
    InvalidPath(String),
    Storage(String),
}

impl std::fmt::Display for GameInstallError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPath(message) | Self::Storage(message) => formatter.write_str(message),
        }
    }
}

pub fn game_install_status() -> GameInstallStatus {
    match load() {
        Ok(settings) => install_status(settings.game_log),
        Err(error) => unavailable_status(error),
    }
}

/// Select an install, channel directory, or direct Game.log path. `None` restores autodetection.
pub fn set_game_install(path: Option<&str>) -> Result<GameInstallStatus, GameInstallError> {
    let game_log = path
        .map(resolve_game_log)
        .transpose()
        .map_err(GameInstallError::InvalidPath)?;
    let _lock = SETTINGS_LOCK.lock().map_err(|_| {
        GameInstallError::Storage("Could not access the installation setting.".into())
    })?;
    let path = settings_path().ok_or_else(|| GameInstallError::Storage(NO_FOLDER.into()))?;
    // Choosing an installation is also how a player replaces an unreadable file.
    let mut settings = load_or_replace(&path);
    settings.game_log = game_log;
    save_to(&path, &settings).map_err(GameInstallError::Storage)?;
    Ok(install_status(settings.game_log))
}

/// The settings to change. An unreadable file is replaced, but it may have held
/// a "no" to automatic updates, so that stays the answer until the player asks.
fn load_or_replace(path: &Path) -> Settings {
    load_from(path).unwrap_or_else(|_| Settings {
        auto_update: false,
        ..Settings::default()
    })
}

/// Whether new versions may be installed without asking. An unreadable file
/// may hold a "no", so it counts as one.
pub fn auto_update(file: &Path) -> bool {
    load_from(file).is_ok_and(|settings| settings.auto_update)
}

pub fn set_auto_update(file: &Path, automatic: bool) -> Result<(), String> {
    let _lock = SETTINGS_LOCK
        .lock()
        .map_err(|_| "Could not access the update setting.")?;
    let mut settings = load_from(file)?;
    settings.auto_update = automatic;
    save_to(file, &settings)
}

/// Only what the player has switched on, so a file that can't be read is a "no".
pub fn shares_place_as(file: &Path) -> Option<String> {
    load_from(file).ok()?.shares_place_as
}

pub fn set_shares_place_as(file: &Path, account: Option<String>) -> Result<(), String> {
    set_sharing(file, |settings| &mut settings.shares_place_as, account)
}

/// Delete what versions before 0.14 kept about sharing, or they would go by it
/// if the player goes back to one.
pub fn forget_old_consent(file: &Path) -> Result<(), String> {
    let _lock = SETTINGS_LOCK
        .lock()
        .map_err(|_| "Could not access the community setting.")?;
    let mut settings = load_from(file)?;
    if settings.other.remove(OLD_CONSENT).is_none() {
        return Ok(());
    }
    save_to(file, &settings)
}

pub fn shares_vitals_as(file: &Path) -> Option<String> {
    load_from(file).ok()?.shares_vitals_as
}

pub fn set_shares_vitals_as(file: &Path, account: Option<String>) -> Result<(), String> {
    set_sharing(file, |settings| &mut settings.shares_vitals_as, account)
}

fn set_sharing(
    file: &Path,
    choice: fn(&mut Settings) -> &mut Option<String>,
    account: Option<String>,
) -> Result<(), String> {
    let _lock = SETTINGS_LOCK
        .lock()
        .map_err(|_| "Could not access the community setting.")?;
    let mut settings = load_from(file)?;
    if *choice(&mut settings) == account {
        return Ok(());
    }
    *choice(&mut settings) = account;
    save_to(file, &settings)
}

pub fn community(file: &Path) -> Option<Community> {
    load_from(file).ok()?.community
}

/// Like the update setting, this never replaces a file that can't be read.
pub fn set_community(file: &Path, community: Option<Community>) -> Result<(), String> {
    let _lock = SETTINGS_LOCK
        .lock()
        .map_err(|_| "Could not access the community setting.")?;
    let mut settings = load_from(file)?;
    if settings.community == community {
        return Ok(());
    }
    settings.community = community;
    save_to(file, &settings)
}

pub fn haul_progress(file: &Path) -> Vec<HaulProgress> {
    load_from(file).map_or_else(|_| Vec::new(), |settings| settings.haul_progress)
}

pub fn set_haul_progress(file: &Path, progress: Vec<HaulProgress>) -> Result<(), String> {
    let _lock = SETTINGS_LOCK
        .lock()
        .map_err(|_| "Could not access the community setting.")?;
    let mut settings = load_from(file)?;
    if settings.haul_progress == progress {
        return Ok(());
    }
    settings.haul_progress = progress;
    save_to(file, &settings)
}

pub fn game_log_path() -> Result<PathBuf, String> {
    match load()?.game_log {
        Some(path) => Ok(path),
        None => detected_log().map(|(path, _)| path),
    }
}

fn detected_log() -> Result<(PathBuf, &'static str), String> {
    if let Some(path) =
        env::var_os("STAR_MAP_GAME_LOG").filter(|path| !path.to_string_lossy().trim().is_empty())
    {
        return Ok((PathBuf::from(path), "environment"));
    }
    crate::game_log::default_log_path().map(|path| (path, "automatic"))
}

fn install_status(configured: Option<PathBuf>) -> GameInstallStatus {
    let configured_path = configured.as_ref().map(|path| path.display().to_string());
    let (path, source) = match configured.map(|path| (path, "configured")) {
        Some(selection) => selection,
        None => match detected_log() {
            Ok(detected) => detected,
            Err(error) => return unavailable_status(error),
        },
    };
    let error = if !path.is_file() {
        Some("Launch Star Citizen from this installation to create Game.log.".into())
    } else if File::open(&path).is_err() {
        Some("The companion could not open this Game.log. Check the file permissions.".into())
    } else {
        None
    };
    GameInstallStatus {
        configured_path,
        log_path: Some(path.display().to_string()),
        source,
        error,
    }
}

fn unavailable_status(error: String) -> GameInstallStatus {
    GameInstallStatus {
        configured_path: None,
        log_path: None,
        source: "automatic",
        error: Some(error),
    }
}

fn resolve_game_log(input: &str) -> Result<PathBuf, String> {
    let input = input.trim();
    let input = input
        .strip_prefix('"')
        .and_then(|path| path.strip_suffix('"'))
        .unwrap_or(input);
    let path = Path::new(input);
    if !path.is_absolute() {
        return Err(
            "Enter the full path to a Star Citizen install folder or Game.log file.".into(),
        );
    }
    if path.is_file()
        && path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Game.log"))
    {
        return Ok(path.to_path_buf());
    }
    if !path.exists() {
        return Err("This path does not exist on the computer running the companion.".into());
    }
    let channel_folders = std::iter::once(path.to_path_buf())
        .chain(CHANNELS.iter().map(|channel| path.join(channel)))
        .chain(
            CHANNELS
                .iter()
                .map(|channel| path.join("StarCitizen").join(channel)),
        );
    let mut pending_log = None;
    for folder in channel_folders {
        let log = folder.join("Game.log");
        if log.is_file() {
            return Ok(log);
        }
        if pending_log.is_none() && folder.join("Bin64/StarCitizen.exe").is_file() {
            pending_log = Some(log);
        }
    }
    pending_log.ok_or_else(|| {
        "No Star Citizen installation was found at this path. Enter the game folder, a channel folder, or the full Game.log path.".into()
    })
}

/// The folder for everything the companion keeps between sessions.
pub fn folder() -> Option<PathBuf> {
    settings_path()?.parent().map(Path::to_path_buf)
}

pub fn settings_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base =
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    base.map(|base| base.join("star-map-companion/settings.json"))
}

fn load() -> Result<Settings, String> {
    settings_path().map_or_else(|| Ok(Settings::default()), |path| load_from(&path))
}

fn load_from(path: &Path) -> Result<Settings, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            "Could not read the installation setting. Use automatic detection to reset it.".into()
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Settings::default()),
        Err(_) => Err("Could not read the installation setting.".into()),
    }
}

fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    const SAVE_ERROR: &str = "Could not save the setting.";
    let folder = path.parent().ok_or(NO_FOLDER)?;
    fs::create_dir_all(folder).map_err(|_| SAVE_ERROR)?;
    let bytes = serde_json::to_vec_pretty(settings).map_err(|_| SAVE_ERROR)?;

    // Write beside the settings file so a reader always observes a complete selection.
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|_| SAVE_ERROR)?;
    let written = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    if written.and_then(|_| fs::rename(&temporary, path)).is_err() {
        let _ = fs::remove_file(temporary);
        return Err(SAVE_ERROR.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        let folder =
            env::temp_dir().join(format!("companion-settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder.join("settings.json")
    }

    #[test]
    fn a_file_from_an_older_version_updates_by_default() {
        let file = file("older");
        assert!(auto_update(&file), "no file yet");
        fs::write(&file, r#"{"game_log": "/games/Game.log"}"#).unwrap();
        assert!(auto_update(&file));
        assert_eq!(
            load_from(&file).unwrap().game_log,
            Some(PathBuf::from("/games/Game.log"))
        );
    }

    #[test]
    fn each_setting_survives_changing_the_other() {
        let file = file("both");
        fs::write(&file, r#"{"game_log": "/games/Game.log", "future": [1]}"#).unwrap();
        set_auto_update(&file, false).unwrap();
        let mut settings = load_from(&file).unwrap();
        assert_eq!(settings.game_log, Some(PathBuf::from("/games/Game.log")));
        settings.game_log = None;
        save_to(&file, &settings).unwrap();
        assert!(!auto_update(&file));
        assert_eq!(
            load_from(&file).unwrap().other["future"],
            serde_json::json!([1])
        );
    }

    #[test]
    fn the_community_is_remembered_beside_the_other_settings() {
        let file = file("community");
        fs::write(&file, r#"{"auto_update": false, "future": 1}"#).unwrap();
        assert_eq!(community(&file), None);
        let remembered = Community {
            address: "https://community.example".into(),
            name: "Example".into(),
            account: None,
        };
        set_community(&file, Some(remembered.clone())).unwrap();
        assert_eq!(community(&file), Some(remembered));
        assert!(!auto_update(&file));
        set_community(&file, None).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("community") && text.contains("future"));
    }

    #[test]
    fn nothing_is_shared_until_the_player_says_so() {
        let file = file("share");
        let (nobody, mira) = (None, Some("mira".to_owned()));
        assert_eq!(shares_place_as(&file), nobody, "no file yet");
        // As 0.9.0 leaves it.
        let before = r#"{"game_log": null, "auto_update": false, "community": {
            "address": "https://community.example", "name": "Example", "account": null}}"#;
        fs::write(&file, before).unwrap();
        assert_eq!(shares_place_as(&file), nobody);
        set_auto_update(&file, true).unwrap();
        assert_eq!(shares_place_as(&file), nobody);
        set_shares_place_as(&file, mira.clone()).unwrap();
        assert_eq!(shares_place_as(&file), mira);
        set_community(&file, None).unwrap();
        assert_eq!(shares_place_as(&file), mira);
        set_shares_place_as(&file, None).unwrap();
        assert_eq!(shares_place_as(&file), nobody);
        assert!(
            !fs::read_to_string(&file)
                .unwrap()
                .contains("shares_place_as")
        );
        // How they are doing is another choice.
        assert_eq!(shares_vitals_as(&file), nobody);
        set_shares_vitals_as(&file, mira.clone()).unwrap();
        assert_eq!(
            (shares_place_as(&file), shares_vitals_as(&file)),
            (nobody, mira)
        );
        set_shares_vitals_as(&file, None).unwrap();
        assert!(auto_update(&file));
    }

    #[test]
    fn what_was_agreed_to_before_0_14_is_deleted_and_never_counts() {
        let file = file("old-consent");
        let before = r#"{"auto_update": false, "shares_as": "mira", "future": 1}"#;
        fs::write(&file, before).unwrap();
        assert_eq!(shares_place_as(&file), None);
        assert_eq!(shares_vitals_as(&file), None);
        forget_old_consent(&file).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("mira") && text.contains("future"));
        assert!(!auto_update(&file));
        // What is agreed to now stays.
        set_shares_place_as(&file, Some("mira".into())).unwrap();
        forget_old_consent(&file).unwrap();
        assert_eq!(shares_place_as(&file), Some("mira".into()));
        fs::write(&file, "{").unwrap();
        assert!(forget_old_consent(&file).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{");
    }

    #[test]
    fn a_sign_in_remembered_by_0_7_0_still_loads() {
        let file = file("before-ranks");
        fs::write(
            &file,
            r#"{"game_log": null, "auto_update": false, "community": {
                "address": "https://community.example", "name": "Example",
                "account": {"id": "a1", "name": "Mira", "role": "member"}}}"#,
        )
        .unwrap();
        let account = community(&file).unwrap().account.unwrap();
        assert_eq!((account.name.as_str(), account.rank), ("Mira", None));
        assert_eq!(account.permissions, None);
        assert!(!auto_update(&file));
    }

    #[test]
    fn an_unreadable_file_neither_updates_nor_is_overwritten() {
        let file = file("broken");
        fs::write(&file, "{").unwrap();
        assert!(!auto_update(&file));
        assert!(set_auto_update(&file, true).is_err());
        assert_eq!(community(&file), None);
        assert!(set_community(&file, None).is_err());
        assert_eq!(shares_place_as(&file), None);
        assert!(set_shares_place_as(&file, Some("mira".into())).is_err());
        let replacing = load_or_replace(&file);
        assert!(!replacing.auto_update && replacing.shares_place_as.is_none());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{");
    }

    #[test]
    fn version_0_12_can_read_what_is_kept_of_hauls() {
        #[derive(Deserialize)]
        struct Then {
            #[serde(flatten)]
            claim: Claim,
            revision: u64,
            #[serde(default)]
            epoch: String,
            #[serde(flatten)]
            done: Places,
            #[serde(default)]
            sending: Places,
            #[serde(default)]
            left: Option<Progress>,
        }
        let file = file("hauls-then");
        let places = |place: &str| Places {
            pickups: BTreeSet::from([place.into()]),
            deliveries: BTreeSet::new(),
        };
        let mut kept = HaulProgress {
            claim: Claim {
                server: "s".into(),
                id: "h1".into(),
                part: "p1".into(),
                claim: "c1".into(),
            },
            revision: 5,
            epoch: "e1".into(),
            done: places("everus"),
            sending: places("lorville"),
            undone: places("baijini"),
            left: None,
        };
        set_haul_progress(&file, vec![kept.clone()]).unwrap();
        assert_eq!(haul_progress(&file), [kept.clone()]);
        let then = &load_from(&file).unwrap().haul_progress;
        let then: Then = serde_json::from_value(serde_json::json!(then[0])).unwrap();
        assert_eq!((then.claim, then.revision), (kept.claim.clone(), 5));
        assert_eq!((then.epoch.as_str(), then.left), ("e1", None));
        assert_eq!((&then.done, &then.sending), (&kept.done, &kept.sending));
        // Nothing new is in the file as long as there is nothing to say.
        kept.undone = Places::default();
        set_haul_progress(&file, vec![kept]).unwrap();
        assert!(!fs::read_to_string(&file).unwrap().contains("undone"));
    }
}
