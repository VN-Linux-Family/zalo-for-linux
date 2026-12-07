//! Call tones decoded by Symphonia and played through `rodio`.
//!
//! The stream is opened lazily and only while the notice/call needs a tone, so a
//! silent window keeps no audio buffers.

use std::fs::File;
use std::path::Path;

use rodio::source::Source;
use rodio::{Decoder, MixerDeviceSink, Player};

use crate::gui::assets::Assets;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Sound {
    #[default]
    None,
    Ringtone,
    Ringback,
    End,
}

pub struct SoundPlayer {
    assets: Assets,
    device: Option<MixerDeviceSink>,
    player: Option<Player>,
    current: Sound,
    failed: bool,
}

impl SoundPlayer {
    #[must_use]
    pub fn new(assets: Assets) -> Self {
        Self {
            assets,
            device: None,
            player: None,
            current: Sound::None,
            failed: false,
        }
    }

    pub fn stop(&mut self) {
        if let Some(player) = self.player.as_ref() {
            player.stop();
        }
        self.current = Sound::None;
    }

    pub fn play(&mut self, sound: Sound, looping: bool) {
        if sound == Sound::None {
            self.stop();
            return;
        }
        if self.current == sound {
            return;
        }
        if self.failed {
            return;
        }
        self.ensure_device();
        let Some(player) = self.player.as_ref() else {
            return;
        };
        player.clear();
        let file_name = match sound {
            Sound::Ringtone => "zalo_ringtone.wav",
            Sound::Ringback => "zalo_ringback.mp3",
            Sound::End => "endcall.mp3",
            Sound::None => return,
        };
        let path = self.assets.sound_path(file_name);
        if let Some(source) = decoder(&path, looping) {
            player.append(source);
            self.current = sound;
        }
    }

    fn ensure_device(&mut self) {
        if self.device.is_some() {
            return;
        }
        match rodio::DeviceSinkBuilder::open_default_sink() {
            Ok(mut device) => {
                device.log_on_drop(false);
                let player = Player::connect_new(device.mixer());
                player.set_volume(0.7);
                self.device = Some(device);
                self.player = Some(player);
            }
            Err(error) => {
                crate::zcall_log!("[zcall-ui] audio output unavailable: {error}");
                self.failed = true;
            }
        }
    }
}

fn decoder(path: &Path, looping: bool) -> Option<Box<dyn Source + Send>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => {
            crate::zcall_log!(
                "[zcall-ui] cannot open call tone {}: {error}",
                path.display()
            );
            return None;
        }
    };
    let decoded = match Decoder::try_from(file) {
        Ok(decoded) => decoded,
        Err(error) => {
            crate::zcall_log!(
                "[zcall-ui] cannot decode call tone {}: {error}",
                path.display()
            );
            return None;
        }
    };
    if looping {
        Some(Box::new(decoded.repeat_infinite()))
    } else {
        Some(Box::new(decoded))
    }
}
