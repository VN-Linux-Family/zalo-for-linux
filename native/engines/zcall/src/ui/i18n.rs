//! The zcall locale dictionary, kept in this file like zcap's strings.
//!
//! Keys arrive from Zalo's call state, so unknown keys fall back to the key
//! itself. No file is read and no map is built at process start.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Locale {
    Vi,
    En,
}

impl Locale {
    #[must_use]
    pub fn parse(value: &str) -> Self {
        if value == "en" {
            Self::En
        } else {
            Self::Vi
        }
    }
}

#[derive(Default, Debug)]
pub struct Params {
    pub inviter: String,
    pub duration: Option<u64>,
    pub count: Option<u32>,
    pub names: Vec<String>,
}

pub struct I18n {
    locale: Locale,
}

impl I18n {
    #[must_use]
    pub const fn new(locale: Locale) -> Self {
        Self { locale }
    }

    #[must_use]
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    pub const fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    #[must_use]
    pub fn tr<'a>(&self, key: &'a str) -> &'a str {
        let Some((en, vi)) = message(key) else {
            return key;
        };
        match self.locale {
            Locale::Vi => vi,
            Locale::En => en,
        }
    }

    /// Expands `{name}` placeholders. Used when call state changes, not per frame.
    #[must_use]
    pub fn t(&self, key: &str, params: &Params) -> String {
        let template = self.tr(key);
        let mut out = String::with_capacity(template.len() + 32);
        let mut rest = template;
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let Some(end) = rest[start..].find('}') else {
                out.push_str(&rest[start..]);
                return out;
            };
            let name = &rest[start + 1..start + end];
            match name {
                "inviter" => out.push_str(&params.inviter),
                "count" => {
                    if let Some(count) = params.count {
                        out.push_str(&count.to_string());
                    }
                }
                "duration" => {
                    if let Some(duration) = params.duration {
                        out.push_str(&duration.to_string());
                    }
                }
                "names" => {
                    for (index, name) in params.names.iter().enumerate() {
                        if index > 0 {
                            out.push_str(", ");
                        }
                        if name.is_empty() {
                            out.push_str(self.tr("member"));
                        } else {
                            out.push_str(name);
                        }
                    }
                }
                _ => {}
            }
            rest = &rest[start + end + 1..];
        }
        out.push_str(rest);
        out
    }
}

fn message(key: &str) -> Option<(&'static str, &'static str)> {
    media_message(key).or_else(|| call_message(key))
}

fn media_message(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "self" => ("You", "Bạn"),
        "peerCamOff" => ("Camera is off", "Đã tắt camera"),
        "peerMicOff" => ("Microphone is off", "Đã tắt micro"),
        "peerSharing" | "sharing" => ("Screen is being shared", "Đang chia sẻ màn hình"),
        "compact" => ("Minimize", "Thu gọn"),
        "expand" => ("Expand", "Phóng to"),
        "screen" => ("Share screen", "Chia sẻ màn hình"),
        "stopScreen" | "stopShare" => ("Stop screen sharing", "Dừng chia sẻ màn hình"),
        "screenFailed" => ("Screen sharing failed", "Không thể chia sẻ màn hình"),
        "end" => ("End call", "Kết thúc"),
        "mute" => ("Mute microphone", "Tắt micro"),
        "unmute" => ("Unmute microphone", "Bật micro"),
        "cameraOff" => ("Turn camera off", "Tắt camera"),
        "cameraOn" => ("Turn camera on", "Bật camera"),
        "noCamera" => ("No camera available", "Không có camera"),
        "chooseCamera" => ("Choose camera", "Chọn camera"),
        "fullscreen" => ("Full screen (F11)", "Toàn màn hình (F11)"),
        "leaveFullscreen" => ("Exit full screen (Esc)", "Thoát toàn màn hình (Esc)"),
        "devices" => ("Devices", "Thiết bị"),
        "deviceSettings" => ("Device settings", "Cài đặt thiết bị"),
        "layout" => ("Change layout", "Đổi bố cục"),
        "speakerLayout" => ("Speaker layout", "Bố cục người nói chính"),
        "gridLayout" => ("Grid layout", "Bố cục lưới"),
        "pin" => ("Click to pin / unpin", "Bấm để ghim / bỏ ghim"),
        "member" => ("Participant", "Thành viên"),
        "calling" => ("Calling…", "Đang gọi…"),
        "ringing" | "groupRinging" => ("Ringing…", "Đang đổ chuông…"),
        "busy" => ("Busy", "Bận"),
        "declined" => ("Declined", "Từ chối"),
        "notPickup" => ("No answer", "Không nhấc máy"),
        "notRingring" => ("Could not ring", "Không đổ chuông được"),
        "disconnected" => (
            "Disconnected from the calling service",
            "Mất kết nối với bộ gọi điện",
        ),
        "addMember" => ("Add participant", "Thêm thành viên"),
        "muteMember" => ("Mute participant", "Tắt tiếng thành viên"),
        "unmuteMember" => ("Unmute participant", "Bật tiếng thành viên"),
        "removeMember" => ("Remove from call", "Mời ra khỏi cuộc gọi"),
        "chooseMic" => ("Choose microphone", "Chọn micro"),
        "chooseSpeaker" => ("Choose speaker", "Chọn loa"),
        "muteSpeaker" => ("Mute speaker", "Tắt loa"),
        "unmuteSpeaker" => ("Unmute speaker", "Bật loa"),
        "defaultDevice" => ("Default device", "Thiết bị mặc định"),
        "chooseScreen" => ("Entire screen", "Toàn màn hình"),
        "chooseWindow" => ("Choose a window", "Chọn cửa sổ"),
        "noDevices" => ("No devices found", "Không tìm thấy thiết bị"),
        "noWindows" => ("No other windows", "Không có cửa sổ khác"),
        "empty" => ("Empty", "Trống"),
        "micVolume" => ("Microphone volume", "Âm lượng micro"),
        "micAutoGain" => ("Auto-adjust volume", "Tự động chỉnh âm lượng"),
        "micModeAuto" => ("Auto", "Tự động"),
        "micModeManual" => ("Manual", "Thủ công"),
        "micHint" => (
            "Speak at a normal level: the meter should not reach red.",
            "Nói to bình thường: vạch không nên chạm đỏ.",
        ),
        _ => return None,
    })
}

fn call_message(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "incoming" => ("Incoming call", "Cuộc gọi đến"),
        "incomingVideo" => ("Incoming video call", "Cuộc gọi video đến"),
        "answer" => ("Answer", "Trả lời"),
        "reject" => ("Decline", "Từ chối"),
        "close" => ("Close", "Đóng"),
        "answerNoCamera" => ("Answer with camera off", "Trả lời không mở camera"),
        "groupInvite" => (" invited you to a group call", " mời bạn vào cuộc gọi nhóm"),
        "ended" => ("Call ended", "Đã kết thúc"),
        "ending" => ("Ending…", "Đang kết thúc…"),
        "chooseDevices" => ("Choose microphone and speaker", "Chọn micro và loa"),
        "missingPackages" => ("Calling requires additional system packages. Install with:", "Gọi điện cần thêm gói hệ thống. Cài bằng:"),
        "incomingVoice" => ("Incoming voice call", "Cuộc gọi thoại đến"),
        "connecting" => ("Connecting…", "Đang kết nối…"),
        "connected" => ("Connected", "Đã kết nối"),
        "endedWithDuration" => ("Ended — {duration} s", "Kết thúc — {duration} giây"),
        "recipientUnreachable" => ("The recipient is unreachable", "Người nhận không liên lạc được"),
        "recipientNoAnswer" => ("The recipient did not answer", "Người nhận không trả lời"),
        "recipientDeclined" => ("The recipient declined", "Người nhận đã từ chối"),
        "callFailed" => ("Call failed", "Không gọi được"),
        "serverUnreachable" => ("Could not connect to the server", "Không kết nối được máy chủ"),
        "groupUnsupported" => ("This group call is not compatible", "Cuộc gọi nhóm không tương thích"),
        "groupCallIgnored" => ("Ignored group call", "Đã bỏ qua cuộc gọi nhóm"),
        "groupEnded" => ("Group call ended", "Cuộc gọi nhóm đã kết thúc"),
        "groupCallFailed" => ("Could not start the group call", "Không gọi được nhóm"),
        "groupCallFailedReason" => ("Group call failed: {message}", "Không gọi được nhóm: {message}"),
        "groupJoinRejected" => ("Could not join the group call (server rejected the request)", "Không vào được cuộc gọi nhóm (máy chủ từ chối)"),
        "groupDeclined" => ("Declined the group call", "Đã từ chối cuộc gọi nhóm"),
        "groupKicked" => ("You were removed from the call", "Bạn đã bị mời ra khỏi cuộc gọi"),
        "groupNoAnswer" => ("No one answered", "Không ai trả lời"),
        "groupCancelled" => ("Group call cancelled", "Đã huỷ cuộc gọi nhóm"),
        "groupCalling" => ("Calling group…", "Đang gọi nhóm…"),
        "groupWaitingOthers" => ("Waiting for others…", "Đang chờ người khác…"),
        "groupParticipants" => ("{count} people: You, {names}", "{count} người: Bạn, {names}"),
        "incomingGroupInvite" => ("{inviter} invited you to a group call", "{inviter} mời bạn vào cuộc gọi nhóm"),
        "incomingGroupUnsupported" => ("{inviter} invited you to a group call. Group calls are not supported on Linux.", "{inviter} mời bạn vào cuộc gọi nhóm. Gọi nhóm chưa được hỗ trợ trên Linux."),
        "audioMicSpeakerFailed" => ("Could not open the microphone or speakers. Check PipeWire / PulseAudio.", "Không mở được micro và loa. Kiểm tra PipeWire / PulseAudio."),
        "audioMicFailed" => ("Could not open the microphone; the other person cannot hear you. Check PipeWire / PulseAudio.", "Không mở được micro, bên kia không nghe thấy bạn. Kiểm tra PipeWire / PulseAudio."),
        "audioSpeakerFailed" => ("Could not play audio through the speakers. Check PipeWire / PulseAudio.", "Không phát được âm thanh ra loa. Kiểm tra PipeWire / PulseAudio."),
        "unknownCaller" => ("Someone", "Ai đó"),
        "reconnecting" => ("Zalo is reconnecting…", "Zalo đang kết nối lại…"),
        "recipientBusy" => ("Recipient is busy", "Người nhận đang bận"),
        "memberDisconnected" => ("Disconnected", "Mất kết nối"),
        "cameraLost" => ("Connection to the current camera is lost", "Mất kết nối camera hiện tại"),
        "cameraConnected" => ("Camera is ready", "Camera đã sẵn sàng"),
        "switchingConnection" => ("Switching internet connection...", "Đang chuyển kết nối mạng..."),
        "unstableConnection" => ("Your connection is unstable", "Kết nối không ổn định"),
        "poorConnection" => ("Call ended due to poor connection", "Cuộc gọi kết thúc do kết nối kém"),
        "groupFull" => ("The room is full", "Phòng đã đủ người"),
        "groupShareStopped" => ("Screen sharing stopped", "Đã dừng chia sẻ màn hình"),
        "speaker" => ("Speaker", "Loa"),
        "microphone" => ("Microphone", "Micro"),
        _ => return None,
    })
}

#[cfg(test)]
#[path = "../tests/ui/i18n.rs"]
mod tests;
