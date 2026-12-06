//! `#TIME | #MESSAGE` log used by `ZaloCap` on both platforms.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

static LOG_FILE: OnceLock<std::path::PathBuf> = OnceLock::new();

pub fn init(app_dir: Option<PathBuf>) {
    let path = app_dir
        .map(|dir| dir.join("scrshot.log"))
        .or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .filter(|value| !value.is_empty())
                        .map(|home| PathBuf::from(home).join(".config"))
                })
                .map(|config| config.join("ZaloData/scrshot.log"))
        })
        .unwrap_or_else(|| PathBuf::from("/tmp/scrshot.log"));
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = OpenOptions::new().create(true).append(true).open(&path);
    let _ = LOG_FILE.set(path);
}

fn write(level: &str, message: &str) {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let line = format!("#{millis} | {level} {message}\n");
    eprint!("{line}");
    if let Some(path) = LOG_FILE.get()
        && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

pub fn info(message: impl AsRef<str>) {
    write("INFO", message.as_ref());
}

pub fn warn(message: impl AsRef<str>) {
    write("WARN", message.as_ref());
}

pub fn error(message: impl AsRef<str>) {
    write("ERROR", message.as_ref());
}
