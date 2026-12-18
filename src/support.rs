//! Debug log (`%APPDATA%\usb-monitor-toggle\app.log`) and autostart registration.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};

const APP_NAME: &str = "usb-monitor-toggle";

fn app_dir() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|a| PathBuf::from(a).join(APP_NAME))
}

/// Append one line to the log file. Never fails the caller.
pub fn log(msg: &str) {
    let Some(dir) = app_dir() else { return };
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
