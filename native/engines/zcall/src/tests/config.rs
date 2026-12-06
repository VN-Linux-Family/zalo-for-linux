use super::*;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_ini(contents: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("zcall-config-{}-{nanos}.ini", std::process::id()));
    std::fs::write(&path, contents).unwrap();
    path
}

#[test]
fn missing_ini_yields_no_overrides() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "zcall-config-missing-{}-{nanos}.ini",
        std::process::id()
    ));
    let config = CallConfig::load_from_path(&path);
    assert_eq!(config.effective(&json!({})), json!({}));
}

#[test]
fn ini_parses_known_keys_and_ignores_unknown() {
    let path = temp_ini("; comment\n[video]\nmaxBitrate=900\nshrScreenFps=20\nunknownKey=x\n");
    let config = CallConfig::load_from_path(&path);
    assert_eq!(
        config.effective(&json!({})),
        json!({"maxBitrate": 900, "shrScreenFps": 20})
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn session_config_wins_over_ini() {
    let path = temp_ini("shrScreenFps=20\naudioGainControl=0\n");
    let config = CallConfig::load_from_path(&path);
    assert_eq!(
        config.effective(&json!({"shrScreenFps": 30})),
        json!({"shrScreenFps": 30, "audioGainControl": false})
    );
    std::fs::remove_file(path).unwrap();
}
