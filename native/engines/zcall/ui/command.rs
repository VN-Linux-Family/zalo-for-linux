//! Every interactive control of the ported UI maps to one of these commands.
//!
//! The custom buttons of the legacy `plugins/zcall` window are all represented:
//! `#screen`, `#cam`, `#camCaret`, `#end`, `#mute`, `#micCaret`, `#full`,
//! `#invite`, `#layout`, `#settings`, `#compactBtn`, plus the incoming notice's
//! `#reject`, `#accept`, `#noCam` and `#close` controls.

use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub enum Action {
    /// `#end`
    Hangup,
    /// `#mute`
    Mute { on: bool },
    /// `#cam`
    Camera { on: bool },
    /// Speaker toggle from the specification.
    Speaker { off: bool },
    /// `#invite` (video and group)
    InviteMembers,
    /// `#accept`, `#noCam`, or the incoming accept button.
    Accept { cam_off: bool },
    /// `#reject` and `#close`.
    Reject,
    /// Share menu: "Entire screen".
    ScreenStartMonitor { request: u32 },
    /// Stop screen sharing.
    ScreenStop,
    /// Share menu: "Choose a window" (`#screen` continuation).
    ListScreenSources,
    /// Report the render width of a group tile to the engine.
    Tile { src: u32, width: u32 },
    /// Ask our own encoder for a fresh key frame.
    Keyframe,
    /// `#settings`, `#camCaret`, `#micCaret` and the device dialog.
    ListDevices,
    /// Device settings dialog.
    MicVolume { value: u8 },
    /// Device settings dialog / mic menu.
    MicAutoGain { on: bool },
    /// Layout and pin diagnostics (`#layout`).
    Log(&'static str),
}

#[derive(Clone, Debug)]
pub enum UiCommand {
    Action(Action),
    /// A menu row whose JSON was prepared when the menu opened.
    Raw(Arc<[u8]>),
}

impl UiCommand {
    #[must_use]
    pub fn raw(bytes: Vec<u8>) -> Self {
        Self::Raw(Arc::from(bytes))
    }
}
