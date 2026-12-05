//! Clipboard access through `arboard`.
//!
//! The clipboard object lives on its own thread: on X11 the selection is owned
//! by the process, so dropping the object would make a copied screenshot
//! disappear. On Wayland `arboard` uses the compositor's data-control protocol.

use std::{
    borrow::Cow,
    io::Read,
    path::PathBuf,
    sync::mpsc::{Sender, channel},
    time::Duration,
};

use arboard::{Clipboard as Arboard, ImageData};
use image::RgbaImage;

use crate::log;

enum Command {
    Image(RgbaImage, Option<Sender<()>>),
    Text(String),
    Files(Vec<PathBuf>),
    Paths(Sender<Vec<String>>),
}

fn ensure_clipboard(slot: &mut Option<Arboard>) -> Option<&mut Arboard> {
    if slot.is_none() {
        match Arboard::new() {
            Ok(clipboard) => *slot = Some(clipboard),
            Err(error) => {
                log::error(format!("clipboard unavailable: {error}"));
                return None;
            }
        }
    }
    slot.as_mut()
}

#[derive(Clone)]
pub struct Clipboard {
    tx: Sender<Command>,
}

impl Clipboard {
    pub fn spawn() -> Self {
        let (tx, rx) = channel::<Command>();
        std::thread::Builder::new()
            .name("zcap-clipboard".into())
            .spawn(move || {
                // Arboard is created on first use so a helper that only
                // captures never opens a clipboard connection.
                let mut clipboard: Option<Arboard> = None;
                while let Ok(command) = rx.recv() {
                    match command {
                        Command::Image(image, done) => {
                            if let Some(clipboard) = ensure_clipboard(&mut clipboard)
                                && let Err(error) = set_image(clipboard, &image)
                            {
                                log::warn(format!("clipboard set image failed: {error}"));
                            }
                            if let Some(done) = done {
                                let _ = done.send(());
                            }
                        }
                        Command::Text(text) => {
                            if let Some(clipboard) = ensure_clipboard(&mut clipboard)
                                && let Err(error) = clipboard.set_text(text)
                            {
                                log::warn(format!("clipboard set text failed: {error}"));
                            }
                        }
                        Command::Files(paths) => {
                            if let Some(clipboard) = ensure_clipboard(&mut clipboard)
                                && let Err(error) = clipboard.set().file_list(&paths)
                            {
                                log::warn(format!("clipboard set files failed: {error}"));
                            }
                        }
                        Command::Paths(reply) => {
                            let files =
                                ensure_clipboard(&mut clipboard).map_or_else(Vec::new, read_paths);
                            let _ = reply.send(files);
                        }
                    }
                }
            })
            .expect("spawn clipboard thread");
        Self { tx }
    }

    /// Publish an image and wait briefly so a response sent by the caller does
    /// not race the renderer reading the clipboard.
    pub fn set_image_wait(&self, image: RgbaImage) -> bool {
        let (done, wait) = channel();
        if self.tx.send(Command::Image(image, Some(done))).is_err() {
            return false;
        }
        wait.recv_timeout(Duration::from_millis(300)).is_ok()
    }

    pub fn set_text(&self, text: String) {
        let _ = self.tx.send(Command::Text(text));
    }

    pub fn set_files(&self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            let _ = self.tx.send(Command::Files(paths));
        }
    }

    /// Read file paths on the clipboard thread. Portal tokens win inside a
    /// Flatpak sandbox: the host hands over document-portal paths instead of
    /// host paths the sandbox cannot open.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        if in_flatpak()
            && let Some(key) = portal_key()
            && let Ok(paths) = crate::filetransfer::retrieve(&key)
            && !paths.is_empty()
        {
            log::info(format!("portal clipboard: {} file(s)", paths.len()));
            return paths;
        }
        let (reply, rx) = channel();
        if self.tx.send(Command::Paths(reply)).is_err() {
            return Vec::new();
        }
        if let Ok(paths) = rx.recv_timeout(Duration::from_millis(500)) {
            return paths;
        }
        log::warn("clipboard read timed out");
        Vec::new()
    }
}

fn in_flatpak() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
        || std::env::var_os("ZCAP_FLATPAK").is_some_and(|value| value == "1")
}

fn portal_key() -> Option<String> {
    use wl_clipboard_rs::paste::{ClipboardType, MimeType, Seat, get_contents};
    let (mut pipe, _) = match get_contents(
        ClipboardType::Regular,
        Seat::Unspecified,
        MimeType::Specific("application/vnd.portal.filetransfer"),
    ) {
        Ok(value) => value,
        Err(error) => {
            log::warn(format!("portal clipboard token read failed: {error}"));
            return None;
        }
    };
    let mut bytes = Vec::new();
    if let Err(error) = pipe.read_to_end(&mut bytes) {
        log::warn(format!("portal clipboard read failed: {error}"));
        return None;
    }
    let key = String::from_utf8_lossy(&bytes)
        .trim_end_matches('\0')
        .trim()
        .to_owned();
    log::info(format!("portal clipboard token length={}", key.len()));
    (!key.is_empty()).then_some(key)
}

fn set_image(clipboard: &mut Arboard, image: &RgbaImage) -> Result<(), arboard::Error> {
    clipboard.set_image(ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: Cow::Owned(image.as_raw().clone()),
    })
}

fn read_paths(clipboard: &mut Arboard) -> Vec<String> {
    if let Ok(paths) = clipboard.get().file_list()
        && !paths.is_empty()
    {
        return paths
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
    }

    if let Ok(text) = clipboard.get_text() {
        let paths = paths_from_text(&text);
        if !paths.is_empty() {
            return paths;
        }
    }

    if let Ok(image) = clipboard.get_image()
        && let Some(image) = RgbaImage::from_raw(
            image.width as u32,
            image.height as u32,
            image.bytes.into_owned(),
        )
        && let Ok(path) = write_temp_image(&image)
    {
        return vec![path.to_string_lossy().into_owned()];
    }
    Vec::new()
}

fn paths_from_text(text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("file://").unwrap_or(line);
        let decoded = percent_decode(line);
        let path = PathBuf::from(decoded);
        if path.is_file() {
            paths.push(path.to_string_lossy().into_owned());
        }
    }
    paths
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn write_temp_image(image: &RgbaImage) -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir().join("zscr");
    std::fs::create_dir_all(&dir)?;
    for index in 0..3 {
        let path = dir.join(format!("zscr_{index}.png"));
        if path.exists() {
            continue;
        }
        image
            .save(&path)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        return Ok(path);
    }
    let path = dir.join("zscr_clipboard.png");
    image
        .save(&path)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris() {
        let dir = std::env::temp_dir();
        let file = dir.join("zcap uri test.png");
        std::fs::write(&file, b"x").unwrap();
        let uri = format!("file://{}\n", file.to_string_lossy().replace(' ', "%20"));
        assert_eq!(
            paths_from_text(&uri),
            vec![file.to_string_lossy().into_owned()]
        );
        let _ = std::fs::remove_file(file);
    }
}
