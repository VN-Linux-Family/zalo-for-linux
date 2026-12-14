//! In-process UI transport: the call window lives in this process.
//!
//! The engine runs on its own thread and the egui window on the main thread.
//! Control messages and compressed video frames cross a Tokio channel pair;
//! no Unix socket, re-exec or shared-memory file is involved.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::ui::{UiAction, UiTransport};

const MAX_VIDEO_FRAME: usize = 8 * 1024 * 1024;
/// Preview frames are disposable: keep the UI queue shallow when a slow
/// renderer falls behind.
const MAX_QUEUED_VIDEO: usize = 64;

pub enum Outbound {
    Json(Value),
    Video {
        local: bool,
        key: bool,
        codec: String,
        data: Vec<u8>,
        src: Option<u32>,
    },
}

pub struct InProcessUiTransport {
    outbound: UnboundedSender<Outbound>,
    actions: Mutex<UnboundedReceiver<UiAction>>,
    queued_video: Arc<AtomicUsize>,
}

impl UiTransport for InProcessUiTransport {
    fn try_recv_action(&self) -> Option<UiAction> {
        self.actions.lock().ok()?.try_recv().ok()
    }

    fn send_message(&self, message: &Value) {
        let _ = self.outbound.send(Outbound::Json(message.clone()));
    }

    fn send_video_frame(&self, key: bool, codec: &str, data: &[u8], src: Option<u32>) {
        self.queue_video(false, key, codec, data, src);
    }

    fn send_local_video_frame(&self, key: bool, codec: &str, data: &[u8], src: Option<u32>) {
        self.queue_video(true, key, codec, data, src);
    }
}

impl InProcessUiTransport {
    fn queue_video(&self, local: bool, key: bool, codec: &str, data: &[u8], src: Option<u32>) {
        if data.is_empty() {
            crate::zcall_debug!(
                "[zcall-ui] preview frame dropped: local={local}, src={src:?}, empty payload"
            );
            return;
        }
        if data.len() > MAX_VIDEO_FRAME {
            crate::zcall_log!(
                "[zcall-ui] preview frame dropped: local={local}, src={src:?}, {} bytes exceeds {}",
                data.len(),
                MAX_VIDEO_FRAME
            );
            return;
        }
        if self.queued_video.load(Ordering::Relaxed) > MAX_QUEUED_VIDEO {
            crate::zcall_debug!(
                "[zcall-ui] preview frame dropped: local={local}, src={src:?}, queue depth exceeds {MAX_QUEUED_VIDEO}"
            );
            return;
        }
        self.queued_video.fetch_add(1, Ordering::Relaxed);
        if self
            .outbound
            .send(Outbound::Video {
                local,
                key,
                codec: codec.to_owned(),
                data: data.to_vec(),
                src,
            })
            .is_err()
        {
            self.queued_video.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

pub struct UiInbox {
    outbound: UnboundedReceiver<Outbound>,
    actions: UnboundedSender<UiAction>,
    queued_video: Arc<AtomicUsize>,
}

impl UiInbox {
    /// Blocks the main thread until the first window-worthy message arrives.
    pub fn recv_blocking(&mut self) -> Option<Outbound> {
        let message = self.outbound.blocking_recv()?;
        if matches!(message, Outbound::Video { .. }) {
            self.queued_video.fetch_sub(1, Ordering::Relaxed);
        }
        Some(message)
    }

    pub fn try_recv(&mut self) -> Option<Outbound> {
        let message = self.outbound.try_recv().ok()?;
        if matches!(message, Outbound::Video { .. }) {
            self.queued_video.fetch_sub(1, Ordering::Relaxed);
        }
        Some(message)
    }

    pub async fn recv(&mut self) -> Option<Outbound> {
        let message = self.outbound.recv().await?;
        if matches!(message, Outbound::Video { .. }) {
            self.queued_video.fetch_sub(1, Ordering::Relaxed);
        }
        Some(message)
    }

    pub fn send_action(&self, action: UiAction) {
        let _ = self.actions.send(action);
    }
}

pub fn channel() -> (InProcessUiTransport, UiInbox) {
    let (outbound_tx, outbound_rx) = mpsc::unbounded_channel();
    let (action_tx, action_rx) = mpsc::unbounded_channel();
    let queued_video = Arc::new(AtomicUsize::new(0));
    (
        InProcessUiTransport {
            outbound: outbound_tx,
            actions: Mutex::new(action_rx),
            queued_video: Arc::clone(&queued_video),
        },
        UiInbox {
            outbound: outbound_rx,
            actions: action_tx,
            queued_video,
        },
    )
}
