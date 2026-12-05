// @ts-nocheck
'use strict';
// Call window drawn by Zalo-Linux itself (plugins/zcall-native-ui): the
// engine sends the call state over a loopback socket and gets the user's
// clicks back. Zalo-Linux passes the socket in ZCALL_UI_PORT / ZCALL_UI_TOKEN;
// without them (engine run on its own) the zenity window is used instead.
//
// Protocol: one JSON object per line.
//   engine -> ui  {type:"state", phase, statusCode, statusParams?, noticeCode?, noticeParams?, name, avatar, since, video, muted, speakerOff, peerCamOff, peerMuted, peerSharing, cameraEncode?, members?}
//                 {type:"keyframe"}                    encode the next camera frame as a key frame
//                 {type:"speaking", src, on}           group: member src is talking (or stopped)
//                 {type:"close", statusCode, statusParams?}
//   ui -> engine  {action:"hangup"|"accept"|"reject"|"mute"|"speaker"|"camera", on?}
//                 {action:"videoFrame", key, data, screen, w, h}   our camera or screen, H.264 Annex-B (base64)
//                 {action:"device", kind:"mic"|"speaker", id}   PulseAudio source / sink ("" = default)
//                 {action:"screen", on}               our screen replaces the camera
//                 {action:"log", text}                a line for the engine log
//                 {action:"tile", src, width}        group: a member's tile is this wide (pixels)
//                 {action:"needkey", why, src?}     decoder broke or its queue filled: PLI to that sender

const net = require('net');
const { CallWindow } = require('./call-window');

// The optional zenity fallback has no Language Core renderer; keep its
// historical Vietnamese labels here. Electron ZCall UI always receives codes.
const FALLBACK_STATUS = Object.freeze({
    calling: 'Đang gọi…',
    ringing: 'Đang đổ chuông…',
    connecting: 'Đang kết nối…',
    connected: 'Đã kết nối',
    ended: 'Đã kết thúc',
    endedWithDuration: 'Kết thúc — {duration} s',
    disconnected: 'Mất kết nối với bộ gọi điện',
    incomingVoice: 'Cuộc gọi thoại đến',
    incomingVideo: 'Cuộc gọi video đến',
    recipientUnreachable: 'Người nhận không liên lạc được',
    recipientNoAnswer: 'Người nhận không trả lời',
    recipientDeclined: 'Người nhận đã từ chối',
    callFailed: 'Không gọi được',
    serverUnreachable: 'Không kết nối được máy chủ',
    groupUnsupported: 'Gọi nhóm chưa được hỗ trợ trên Linux',
    groupCallIgnored: 'Đã bỏ qua cuộc gọi nhóm',
    groupEnded: 'Cuộc gọi nhóm đã kết thúc',
    groupCallFailed: 'Không gọi được nhóm',
    groupJoinRejected: 'Không vào được cuộc gọi nhóm (máy chủ từ chối)',
    groupDeclined: 'Đã từ chối cuộc gọi nhóm',
    groupKicked: 'Bạn đã bị mời ra khỏi cuộc gọi',
    groupNoAnswer: 'Không ai trả lời',
    groupCancelled: 'Đã huỷ cuộc gọi nhóm',
    groupCalling: 'Đang gọi nhóm…',
    groupRinging: 'Đang đổ chuông…',
    groupWaitingOthers: 'Đang chờ người khác…',
    groupParticipants: '{count} người: Bạn, {names}',
    groupCallFailedReason: 'Không gọi được: {message}',
    incomingGroupInvite: '{inviter} mời bạn vào cuộc gọi nhóm',
    incomingGroupUnsupported:
        '{inviter} mời bạn vào cuộc gọi nhóm. Gọi nhóm chưa được hỗ trợ trên Linux.',
    audioMicSpeakerFailed: 'Không mở được micro và loa. Kiểm tra PipeWire / PulseAudio.',
    audioMicFailed:
        'Không mở được micro, bên kia không nghe thấy bạn. Kiểm tra PipeWire / PulseAudio.',
    audioSpeakerFailed: 'Không phát được âm thanh ra loa. Kiểm tra PipeWire / PulseAudio.',
});

function fallbackStatusText(statusCode, statusParams = {}) {
    statusParams = statusParams || {};
    const template = FALLBACK_STATUS[statusCode] || FALLBACK_STATUS.ended;
    return template.replace(/\{([a-zA-Z][a-zA-Z0-9_]*)\}/g, (_match, key) =>
        statusParams[key] === undefined || statusParams[key] === null
            ? ''
            : String(statusParams[key]),
    );
}

class ElectronCallUi {
    constructor({ port, token, log = () => {} }) {
        this.log = log;
        this.cb = {
            hangup: () => {},
            mute: () => {},
            speaker: () => {},
            videoFrame: () => {},
            camera: () => {},
            device: () => {},
            screen: () => {},
        };
        this.incomingCb = null;
        this.state = null;
        this.fallback = null;
        this.buf = '';
        this.sock = net.connect({ host: '127.0.0.1', port }, () => this.sock.write(token + '\n'));
        this.sock.setEncoding('utf8');
        this.sock.on('data', (d) => this._onData(d));
        this.sock.on('error', (e) => {
            this.log('call ui:', e.message);
            this._useFallback();
        });
        this.sock.on('close', () => this._useFallback());
    }

    onHangup(cb) {
        this.cb.hangup = cb;
        if (this.fallback) this.fallback.onHangup(cb);
    }
    onMute(cb) {
        this.cb.mute = cb;
    }
    onSpeaker(cb) {
        this.cb.speaker = cb;
    }
    onVideoFrame(cb) {
        this.cb.videoFrame = cb;
    }
    onCamera(cb) {
        this.cb.camera = cb;
    }
    onDevice(cb) {
        this.cb.device = cb;
    }
    onMicVolume(cb) {
        this.cb.micVolume = cb;
    }
    onMicAutoGain(cb) {
        this.cb.micAutoGain = cb;
    }
    onScreen(cb) {
        this.cb.screen = cb;
    }
    onNeedKey(cb) {
        this.cb.needKey = cb;
    }
    onTile(cb) {
        this.cb.tile = cb;
    }

    open({
        title,
        statusCode = 'calling',
        statusParams = {},
        avatar,
        video = false,
        group = false,
        selfAvatar = '',
        members = null,
    }) {
        this.incomingCb = null;
        const s = {
            phase: 'outgoing',
            statusCode,
            statusParams,
            name: title,
            avatar,
            since: 0,
            video,
            group,
            selfAvatar,
            muted: false,
            speakerOff: false,
        };
        if (members) s.members = members;
        this._state(s);
    }

    // noAnswer: only a dismiss button (a call we cannot take).
    incoming(
        {
            title,
            statusCode,
            statusParams = {},
            avatar,
            video = false,
            noAnswer = false,
            inviter = '',
            group = false,
            selfAvatar = '',
            members = null,
        },
        onAccept,
        onReject,
    ) {
        this.incomingCb = { onAccept, onReject };
        const s = {
            phase: 'incoming',
            statusCode: statusCode || (video ? 'incomingVideo' : 'incomingVoice'),
            statusParams,
            name: title,
            avatar,
            since: 0,
            video,
            group,
            selfAvatar,
            muted: false,
            speakerOff: false,
            noAnswer,
            inviter,
        };
        if (members) s.members = members;
        this._state(s);
        if (this.fallback) this._fallbackIncoming();
    }

    _fallbackIncoming() {
        const s = this.state;
        this.fallback.incoming(
            { title: s.name, text: fallbackStatusText(s.statusCode, s.statusParams) },
            () => this._onAction({ action: 'accept' }),
            (why) => this._onAction({ action: 'reject', why }),
        );
    }

    status(statusCode, since = 0, statusParams = {}) {
        if (!this.state) return;
        this._state({
            ...this.state,
            phase: since
                ? 'connected'
                : this.state.phase === 'incoming'
                  ? 'connecting'
                  : this.state.phase,
            statusCode,
            statusParams,
            since,
        });
    }

    // A coded warning the window keeps showing while the call is up: audio device failure.
    notice(noticeCode, noticeParams = {}) {
        if (!this.state) return;
        this.state = { ...this.state, noticeCode: noticeCode || '', noticeParams };
        this._send({ type: 'state', ...this.state });
        if (this.fallback)
            this.fallback.status(fallbackStatusText(noticeCode, noticeParams), this.state.since);
    }

    // The microphone's source volume (0..100 %) for the window's slider.
    micVolume(pct) {
        if (!this.state) return;
        this.state = { ...this.state, micVolume: pct };
        this._send({ type: 'state', ...this.state });
    }

    // Automatic vs manual microphone volume mode for the window's toggle switch.
    micAutoGain(on) {
        if (!this.state) return;
        this.state = { ...this.state, micAutoGain: !!on };
        this._send({ type: 'state', ...this.state });
    }

    // The loudest of our last 100 ms of microphone (-dBov, 127 = silence): the meter.
    micLevel(level) {
        if (this.state) this._send({ type: 'micLevel', level });
    }

    // The peer turned its camera / mic off or on.
    peer({ camOff, muted, sharing }) {
        if (!this.state) return;
        this._state({
            ...this.state,
            peerCamOff: !!camOff,
            peerMuted: !!muted,
            peerSharing: !!sharing,
        });
    }

    // Group camera: exact width, height, bitrate (bps), fps, keyMs from layer 0.
    setCameraEncode(profile) {
        if (!this.state || !profile) return;
        this._state({ ...this.state, cameraEncode: profile });
    }

    // Group screen share: the shorter side at most maxShort px, bitrate bps.
    setScreenEncode(profile) {
        if (!this.state || !profile) return;
        this._state({ ...this.state, screenEncode: profile });
    }

    requestKeyFrame() {
        this._send({ type: 'keyframe' });
    }

    // The peer's name changed (its alias came after the window opened).
    rename(name) {
        if (!this.state || !name) return;
        this._state({ ...this.state, name });
    }

    // Group: the members (src = UID, name, avatar, muted, camOff, state) for the tiles.
    members(list) {
        if (!this.state) return;
        this._state({ ...this.state, members: list });
    }

    // Group: member src started / stopped talking (tile border, speaker layout).
    speaking(src, on) {
        this._send({ type: 'speaking', src, on: !!on });
    }

    // One received video frame (H.264 Annex-B). The line names the length and the
    // next bin bytes are the frame, so a 720p key frame is not base64 on the
    // renderer thread. src is the member in a group call and is omitted in 1-1.
    // The window still accepts an old message that carries base64 in data.
    video({ key, codec, data, src }) {
        if (this.fallback || !this.sock || this.sock.destroyed) return;
        const payload = Buffer.isBuffer(data) ? data : Buffer.from(data);
        const head = Buffer.from(
            JSON.stringify({ type: 'video', key: !!key, codec, src, bin: payload.length }) + '\n',
        );
        try {
            this.sock.write(Buffer.concat([head, payload]));
        } catch (_) {}
    }

    close(statusCode = 'ended', statusParams = {}) {
        this.incomingCb = null;
        this.state = null;
        this._send({ type: 'close', statusCode: statusCode || 'ended', statusParams });
        if (this.fallback) this.fallback.close(fallbackStatusText(statusCode, statusParams));
    }

    _state(s) {
        this.state = s;
        this._send({ type: 'state', ...s });
        if (this.fallback) {
            const label = fallbackStatusText(s.statusCode, s.statusParams);
            if (s.phase === 'outgoing') this.fallback.open({ title: s.name, text: label });
            else if (s.phase !== 'incoming') this.fallback.status(label, s.since);
        }
    }

    _send(msg) {
        if (this.fallback || this.sock.destroyed) return;
        try {
            this.sock.write(JSON.stringify(msg) + '\n');
        } catch (_) {}
    }

    _onData(d) {
        this.buf += d;
        let i;
        while ((i = this.buf.indexOf('\n')) >= 0) {
            const line = this.buf.slice(0, i);
            this.buf = this.buf.slice(i + 1);
            let m;
            try {
                m = JSON.parse(line);
            } catch (_) {
                continue;
            }
            this._onAction(m);
        }
    }

    _onAction(m) {
        switch (m.action) {
            case 'accept':
                if (this.incomingCb) {
                    const c = this.incomingCb;
                    this.incomingCb = null;
                    c.onAccept(!!m.camStartOff);
                }
                return;
            case 'reject':
                if (this.incomingCb) {
                    const c = this.incomingCb;
                    this.incomingCb = null;
                    c.onReject(m.why || 'reject');
                }
                return;
            case 'hangup':
                if (this.incomingCb) {
                    const c = this.incomingCb;
                    this.incomingCb = null;
                    c.onReject('reject');
                    return;
                }
                this.cb.hangup();
                return;
            case 'videoFrame':
                if (typeof m.data === 'string')
                    this.cb.videoFrame({
                        key: !!m.key,
                        data: Buffer.from(m.data, 'base64'),
                        screen: !!m.screen,
                        w: m.w | 0,
                        h: m.h | 0,
                    });
                return;
            case 'camera':
                this.cb.camera(!!m.on);
                return;
            case 'screen':
                this.cb.screen(!!m.on);
                return;
            case 'tile': // group: the window drew the tile of member src at this many pixels wide
                if (this.cb.tile) this.cb.tile(Number(m.src) >>> 0, Number(m.width) || 0);
                return;
            case 'needkey': // the window's decoder gave up, or its queue is full: PLI to that sender
                if (this.cb.needKey)
                    this.cb.needKey(String(m.why || 'decoder').slice(0, 40), m.src);
                return;
            case 'log':
                this.log('window:', String(m.text || '').slice(0, 300));
                return;
            case 'device':
                if (m.kind === 'mic' || m.kind === 'speaker')
                    this.cb.device(m.kind, typeof m.id === 'string' ? m.id : '');
                return;
            case 'micVolume':
                if (this.cb.micVolume && Number.isFinite(Number(m.value)))
                    this.cb.micVolume(Number(m.value));
                return;
            case 'micAutoGain':
                if (this.state) this.state = { ...this.state, micAutoGain: !!m.on };
                if (this.cb.micAutoGain) this.cb.micAutoGain(!!m.on);
                return;
            case 'mute':
                if (this.state) this.state = { ...this.state, muted: !!m.on };
                this.cb.mute(!!m.on);
                return;
            case 'speaker':
                if (this.state) this.state = { ...this.state, speakerOff: !!m.on };
                this.cb.speaker(!!m.on);
                return;
            default:
                this.log('call ui: unknown action', m.action);
        }
    }

    // The UI socket is gone (Zalo-Linux without the plugin, or it closed):
    // carry on with zenity, re-showing the current state there.
    _useFallback() {
        if (this.fallback) return;
        this.fallback = new CallWindow(this.log);
        this.fallback.onHangup(this.cb.hangup);
        const s = this.state;
        if (!s) return;
        if (s.phase === 'incoming' && this.incomingCb) {
            this._fallbackIncoming();
        } else {
            this.fallback.open({
                title: s.name,
                text: fallbackStatusText(s.statusCode, s.statusParams),
            });
            if (s.since)
                this.fallback.status(fallbackStatusText(s.statusCode, s.statusParams), s.since);
        }
    }
}

// The call window to use: Zalo-Linux's own when it offers one, else zenity.
function createCallUi(log) {
    const port = Number(process.env.ZCALL_UI_PORT);
    const token = process.env.ZCALL_UI_TOKEN;
    if (port && token) return new ElectronCallUi({ port, token, log });
    return new CallWindow(log);
}

module.exports = { ElectronCallUi, createCallUi };
