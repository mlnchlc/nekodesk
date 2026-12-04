//! A small log file for finding out what happened on someone's Mac:
//! ~/Library/Logs/io.github.nekodesk.client/nekodesk.log. It is started afresh once it passes 1 MB.

use std::{
    fmt::Display,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use tauri::{AppHandle, Manager};

const MAX_SIZE: u64 = 1024 * 1024;

static FILE: OnceLock<Mutex<PathBuf>> = OnceLock::new();

pub fn init(app: &AppHandle) {
    let Ok(dir) = app.path().app_log_dir() else {
        return;
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("nekodesk.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_SIZE) {
        let _ = fs::remove_file(&path);
    }
    let _ = FILE.set(Mutex::new(path));
    line(format!(
        "nekodesk {} started on macOS {}",
        app.package_info().version,
        macos_version().unwrap_or_else(|| "?".into())
    ));
}

/// One line, with the time (UTC), in the log file and on stderr.
pub fn line(text: impl Display) {
    let text = text.to_string();
    eprintln!("{text}");
    let Some(file) = FILE.get() else {
        return;
    };
    let path = file.lock().unwrap();
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let (h, m, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&*path) {
        let _ = writeln!(f, "{h:02}:{m:02}:{s:02} {text}");
    }
}

fn macos_version() -> Option<String> {
    let out = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
