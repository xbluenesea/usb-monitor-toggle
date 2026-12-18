//! Persistent state (`%APPDATA%\usb-monitor-toggle\state.json`), debug log, and autostart registration.

use crate::display::PathKey;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};

const APP_NAME: &str = "usb-monitor-toggle";

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// Monitors turned off by this app. Non-empty means the app is in the OFF state.
    #[serde(default)]
    pub disabled: Vec<PathKey>,
}

fn app_dir() -> Result<PathBuf, String> {
    let appdata = std::env::var("APPDATA").map_err(|e| format!("APPDATA not set: {e}"))?;
    Ok(PathBuf::from(appdata).join(APP_NAME))
}

fn state_path() -> Result<PathBuf, String> {
    Ok(app_dir()?.join("state.json"))
}

pub fn load() -> State {
    state_path()
        .ok()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(state: &State) -> Result<(), String> {
    let path = state_path()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("create state dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| format!("write state: {e}"))
}

/// Append one line to `%APPDATA%\usb-monitor-toggle\app.log`. Never fails the caller.
pub fn log(msg: &str) {
    let Ok(dir) = app_dir() else { return };
    let _ = fs::create_dir_all(&dir);
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("app.log"))
    {
        let _ = writeln!(f, "{msg}");
    }
}

/// Register this executable to run at logon (HKCU Run key). Idempotent.
pub fn ensure_autostart() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let value = format!("\"{}\"", exe.display());
    let run = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\Run", KEY_SET_VALUE)
        .map_err(|e| format!("open Run key: {e}"))?;
    run.set_value(APP_NAME, &value)
        .map_err(|e| format!("set Run value: {e}"))
}
