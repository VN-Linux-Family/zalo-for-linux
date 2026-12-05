//! OCR through the Zalo `zocr-host` engine shipped beside the app.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use serde_json::Value;
#[derive(Clone)]
pub struct OcrClient {
    host: PathBuf,
    dir: PathBuf,
}

impl OcrClient {
    #[must_use]
    pub fn discover(exe_dir: &Path) -> Option<Self> {
        let mut dirs = Vec::new();
        if let Some(dir) = crate::assets::env_dir("ZCAP_OCR_DIR") {
            dirs.push(dir);
        }
        if let Some(parent) = exe_dir.parent() {
            dirs.push(parent.join("ocr"));
        }
        dirs.push(exe_dir.join("ocr"));
        for root in crate::assets::roots(exe_dir) {
            dirs.push(root.join("ocr"));
            if let Some(parent) = root.parent() {
                dirs.push(parent.join("ocr"));
            }
        }
        dirs.into_iter().find_map(|dir| {
            let host = dir.join("zocr-host");
            host.is_file().then_some(Self { host, dir })
        })
    }

    pub fn recognize(&self, image: &image::RgbaImage) -> Result<String> {
        let path = std::env::temp_dir().join(format!(
            "zcap-ocr-{}-{}.png",
            std::process::id(),
            crate::save::epoch_seconds()
        ));
        image
            .save(&path)
            .with_context(|| format!("write {}", path.display()))?;

        let token = format!(
            "zcap-{}-{}",
            std::process::id(),
            crate::save::epoch_seconds()
        );
        let mut child = Command::new(&self.host)
            .current_dir(&self.dir)
            .env("ZOCR_AUTH_TOKEN", &token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("spawn {}", self.host.display()))?;

        let result = (|| -> Result<String> {
            let mut stdin = child.stdin.take().context("ocr stdin")?;
            let token_len = u32::try_from(token.len()).context("token length")?;
            stdin.write_all(&token_len.to_le_bytes())?;
            stdin.write_all(token.as_bytes())?;
            stdin.flush()?;

            let path_text = path.to_string_lossy();
            let mut payload = string_payload(&path_text);
            payload.extend_from_slice(&string_payload("png"));
            write_frame(&mut stdin, 1, &payload)?;
            stdin.flush()?;

            let stdout = child.stdout.take().context("ocr stdout")?;
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("zcap-ocr-read".into())
                .spawn(move || {
                    let _ = tx.send(read_reply(stdout));
                })
                .context("spawn ocr reader")?;
            let value = rx
                .recv_timeout(Duration::from_secs(30))
                .context("OCR timed out")??;

            if value.get("ok").and_then(Value::as_bool) == Some(false) {
                bail!(
                    "{}",
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("OCR failed")
                );
            }
            let lines = value
                .pointer("/result/lines")
                .and_then(Value::as_array)
                .map_or_else(String::new, |lines| {
                    lines
                        .iter()
                        .filter_map(|line| line.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n")
                });
            Ok(lines)
        })();

        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&path);
        result
    }
}

fn string_payload(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + text.len());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    out
}

fn write_frame(writer: &mut impl Write, kind: u8, payload: &[u8]) -> Result<()> {
    let length = u32::try_from(payload.len() + 3).context("frame length")?;
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&1u16.to_le_bytes())?;
    writer.write_all(&[kind])?;
    writer.write_all(payload)?;
    Ok(())
}

fn read_reply(mut reader: impl Read) -> Result<Value> {
    let mut length = [0u8; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if !(3..=1024 * 1024).contains(&length) {
        bail!("invalid OCR reply length");
    }
    let mut header = [0u8; 3];
    reader.read_exact(&mut header)?;
    let mut payload = vec![0u8; length - 3];
    reader.read_exact(&mut payload)?;
    if payload.len() < 12 {
        bail!("short OCR reply");
    }
    let json_len = u32::from_le_bytes(payload[8..12].try_into()?) as usize;
    if payload.len() < 12 + json_len {
        bail!("truncated OCR JSON");
    }
    serde_json::from_slice(&payload[12..12 + json_len]).context("parse OCR JSON")
}
