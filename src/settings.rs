use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

const CHANNELS: [&str; 4] = ["LIVE", "PTU", "EPTU", "TECH-PREVIEW"];
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default, Deserialize, Serialize)]
struct Settings {
    game_log: Option<PathBuf>,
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
    let settings = Settings { game_log };
    save(&settings).map_err(GameInstallError::Storage)?;
    Ok(install_status(settings.game_log))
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

fn settings_path() -> Option<PathBuf> {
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
    let Some(path) = settings_path() else {
        return Ok(Settings::default());
    };
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            "Could not read the installation setting. Use automatic detection to reset it.".into()
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Settings::default()),
        Err(_) => Err("Could not read the installation setting.".into()),
    }
}

fn save(settings: &Settings) -> Result<(), String> {
    const SAVE_ERROR: &str = "Could not save the installation setting.";
    let path = settings_path().ok_or("Could not find the user settings folder.")?;
    let folder = path
        .parent()
        .ok_or("Could not find the user settings folder.")?;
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
    if written.and_then(|_| fs::rename(&temporary, &path)).is_err() {
        let _ = fs::remove_file(temporary);
        return Err(SAVE_ERROR.into());
    }
    Ok(())
}
