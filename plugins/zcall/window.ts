// @ts-nocheck
/**
 * plugins/zcall/window.js
 *
 * The call window. The engine (its own process) connects to a loopback
 * socket opened here, sends the call state and gets the user's clicks back;
 * the window is an always-on-top BrowserWindow with the desktop's title bar,
 * laid out as Zalo's macOS call window (ui/call.html, .css, .js; Zalo's own
 * icons, sounds and fonts from app/zcall-assets/). An incoming call shows
 * the notice of incoming.js (ui/incoming.*) first. The socket is passed to
 * the engine in ZCALL_UI_PORT / ZCALL_UI_TOKEN (inherited through the spawn);
 * the engine's first line is the token. Then one JSON object per line.
 * A video frame is the line below with bin set, then exactly that many raw
 * Annex-B bytes (an older engine may still send base64 in data).
 *
 *   engine -> ui  {type:"state", phase, name, avatar, text, since, video, muted,
 *                  speakerOff, peerCamOff, peerMuted, peerSharing, cameraEncode?}
 *                 {type:"video", key, codec, src, bin}   then bin raw H.264 bytes
 *                 {type:"keyframe"}                  the phone needs a key frame
 *                 {type:"speaking", src, on}         group: member src talks (tile border, speaker layout)
 *                 {type:"close", text}
 *   ui -> engine  {action:"hangup"|"accept"|"reject"|"mute"|"speaker"|"camera", on?}
 *                 {action:"videoFrame", key, data, screen, w, h}   our camera or screen, H.264 Annex-B (base64)
 *                 {action:"device", kind:"mic"|"speaker", id}   PulseAudio source / sink ("" = default)
 *                 {action:"screen", on}               our screen replaces the camera
 *
 * phase: outgoing | incoming | connecting | connected | ended.
 *
 * Video: the camera is encoded with WebCodecs (H.264 baseline, software) at the
 * engine's cameraEncode: in a 1-1 call the rung of the server's ladder that the
 * engine picks from the phone's loss reports (send-rate.js: 360p 20 fps 500 kbps
 * at first, up to 720p 24 fps 1100 kbps), key frames at the start, when the
 * engine asks (the phone's PLI) and every keyMs (10 s); in a group call layer 0
 * of the SFU table. That exact size is cut from the camera's centre; the camera
 * is captured at 1280x720 when the size is above 640 px, else 640x360 (asking
 * the device for 480x240 stalled the preview). Without cameraEncode: 15 fps, at
 * most 640 px, a key frame every 2 s. With ZCALL_TEST_VIDEO=1 and no camera, a
 * moving test pattern is sent instead. Sharing the screen replaces the camera
 * (10 fps, at most 1280 px) and ignores cameraEncode.
 *
 * Devices: the ▲ on the micro pill (micro and speakers), on the camera pill,
 * or the gear (all of them) picks the device, also during a call. Microphones and speakers come from PipeWire (pactl), cameras from
 * Chromium; the choice is saved in <userData>/zcall-devices.json and sent to
 * the engine whenever it connects.
 */

'use strict';

const net = require('net');
const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { execFile } = require('child_process');
const incoming = require('./incoming');
const { pathToFileURL } = require('url');
const { createStore } = require('../advanced-settings/store');

// Zalo's macOS call window, measured (CSS px = pt): voice 450x672, video and
// group 640x400 (content, under the desktop's own title bar).
const VOICE_WIDTH = 450;
const VOICE_HEIGHT = 672;
const VIDEO_WIDTH = 640;
const VIDEO_HEIGHT = 400;
const COMPACT_WIDTH = 320; // compact: the picture (180) and the bar (50) in the screen's corner
const COMPACT_HEIGHT = 230;
const COMPACT_MARGIN = 16;
// Video and group windows can be resized, maximized and made full screen;
// below this content size the bar's tools would overlap the pills.
const VIDEO_MIN_WIDTH = 560;
const VIDEO_MIN_HEIGHT = 350;
const STATE_WAIT_MS = 1000; // leaving full screen / maximized is async on Linux
const CLOSE_DELAY_MS = 1500; // keep "Đã kết thúc" visible a moment

// Zalo's own call icons, sounds and fonts (scripts/extract-zcall-assets.js):
// app/ next to the root main.js in a checkout, next to the executable when packaged.
const ASSETS_DIR = (() => {
    const dev = path.join(__dirname, '..', '..', '..', 'app', 'zcall-assets');
    return fs.existsSync(dev)
        ? dev
        : path.join(path.dirname(process.execPath), 'app', 'zcall-assets');
})();

let server = null;
let client = null;
let win = null;
let winReady = false;
let lastState = null;
let closeTimer = null;
let videoMode = false;
let compact = null; // the normal bounds while the window is compact
let camStartOff = false; // "Trả lời không mở camera": the call window starts with the camera off
let sharingScreen = false;
let languageLocale = 'vi';
let expandedAt = 0;

// --- devices: { mic, speaker } PulseAudio names, camera { id, label }; '' / null = default ---
let prefsFile = null;
let prefs = null;

function loadPrefs() {
    if (prefs) return prefs;
    prefs = { mic: '', speaker: '', camera: null, noMicBlock: false, noSpeakerBlock: false };
    try {
        prefsFile = path.join(require('electron').app.getPath('userData'), 'zcall-devices.json');
        Object.assign(prefs, JSON.parse(fs.readFileSync(prefsFile, 'utf8')));
    } catch (_) {
        /* first run */
    }
    return prefs;
}

function savePrefs() {
    if (!prefsFile) return;
    try {
        fs.writeFileSync(prefsFile, JSON.stringify(prefs, null, 2));
    } catch (e) {
        console.error('[zcall-window] save devices:', e.message);
    }
}

function pactl(args) {
    return new Promise((resolve) => {
        execFile('pactl', args, { timeout: 3000 }, (err, out) => resolve(err ? '' : String(out)));
    });
}

// Inputs without the monitors of outputs; outputs. Each { id, label }.
async function listAudio(kind) {
    const json = await pactl(['-f', 'json', 'list', kind]);
    let list = [];
    try {
        const i = json.indexOf('[');
        const parsed = JSON.parse(i >= 0 ? json.slice(i) : json);
        list = parsed.map((d) => ({
            id: d.name,
            label: (d.description && d.description !== '(null)' ? d.description : d.name) || d.name,
        }));
    } catch (_) {
        // pactl without -f json (PulseAudio < 16): names only.
        list = (await pactl(['list', 'short', kind]))
            .split('\n')
            .map((l) => l.split('\t')[1])
            .filter(Boolean)
            .map((n) => ({ id: n, label: n }));
    }
    // Not the monitors, nor the engine's own processed devices (zcall_ec_*: picking them would loop), nor remote network sinks (raop AirPlay), nor null labels.
    return list.filter(
        (d) =>
            !d.id.endsWith('.monitor') &&
            !d.id.startsWith('zcall_ec_') &&
            !d.id.startsWith('raop_sink.') &&
            d.label !== '(null)',
    );
}

async function audioDevices() {
    const [mics, speakers, defMic, defSpeaker] = await Promise.all([
        listAudio('sources'),
        listAudio('sinks'),
        pactl(['get-default-source']),
        pactl(['get-default-sink']),
    ]);
    return {
        mics,
        speakers,
        defaultMic: defMic.trim(),
        defaultSpeaker: defSpeaker.trim(),
        prefs: loadPrefs(),
    };
}

async function listVideo(sender) {
    const win =
        (sender && !sender.isDestroyed() ? sender : null) ||
        (
            require('electron')
                .BrowserWindow.getAllWindows()
                .find((w) => !w.isDestroyed() && !w.zcallWindow) || {}
        ).webContents;
    if (!win || win.isDestroyed()) return [];
    try {
        return await win.executeJavaScript(
            `navigator.mediaDevices.enumerateDevices().then(ds => ds.filter(d => d.kind === 'videoinput').map((d, i) => ({ id: d.deviceId, name: d.label || ('Camera ' + (i + 1)), guid: d.deviceId })))`,
        );
    } catch (_) {
        return [];
    }
}

async function getZaloDeviceList(sender) {
    const d = await audioDevices();
    const cams = await listVideo(sender);
    const p = loadPrefs();

    const otherAudInputDevice = d.mics.map((m) => ({ id: m.id, name: m.label, guid: m.id }));
    const otherAudOutputDevice = d.speakers.map((s) => ({ id: s.id, name: s.label, guid: s.id }));
    const otherVidDevice = cams;

    const defaultAudInputDevice = p.mic
        ? otherAudInputDevice.find((m) => m.id === p.mic) || { id: p.mic, name: p.mic, guid: p.mic }
        : otherAudInputDevice.find((m) => m.id === d.defaultMic) || otherAudInputDevice[0] || null;

    const defaultAudOutputDevice = p.speaker
        ? otherAudOutputDevice.find((s) => s.id === p.speaker) || {
              id: p.speaker,
              name: p.speaker,
              guid: p.speaker,
          }
        : otherAudOutputDevice.find((s) => s.id === d.defaultSpeaker) ||
          otherAudOutputDevice[0] ||
          null;

    const defaultVidDevice = cams.length
        ? cams.find((c) => p.camera && (c.id === p.camera.id || c.name === p.camera.label)) ||
          cams[0]
        : null;

    return {
        autoAudioInput: !p.mic,
        autoAudioOutput: !p.speaker,
        defaultAudInputDevice,
        defaultAudOutputDevice,
        defaultVidDevice,
        otherAudInputDevice,
        otherAudOutputDevice,
        otherVidDevice,
    };
}

function updateDevicesFromZalo(data) {
    if (!data || typeof data !== 'object') return;
    const p = loadPrefs();
    if (data.autoAudioInput !== undefined) {
        p.mic = data.autoAudioInput
            ? ''
            : data.defaultAudInputDevice && data.defaultAudInputDevice.id
              ? String(data.defaultAudInputDevice.id)
              : '';
    } else if (data.defaultAudInputDevice && data.defaultAudInputDevice.id) {
        p.mic = String(data.defaultAudInputDevice.id);
    }
    if (data.autoAudioOutput !== undefined) {
        p.speaker = data.autoAudioOutput
            ? ''
            : data.defaultAudOutputDevice && data.defaultAudOutputDevice.id
              ? String(data.defaultAudOutputDevice.id)
              : '';
    } else if (data.defaultAudOutputDevice && data.defaultAudOutputDevice.id) {
        p.speaker = String(data.defaultAudOutputDevice.id);
    }
    if (data.defaultVidDevice && data.defaultVidDevice.id) {
        p.camera = {
            id: String(data.defaultVidDevice.id),
            label: String(data.defaultVidDevice.name || ''),
        };
    }
    savePrefs();
    sendDevicePrefs();
}

function updateAdvancedOptionsFromZalo(data) {
    if (!data || typeof data !== 'object') return;
    const p = loadPrefs();
    let changed = false;
    if (data.receiveCallWhileNoMicrophoneDetected !== undefined) {
        const val = data.receiveCallWhileNoMicrophoneDetected === false;
        if (p.noMicBlock !== val) {
            p.noMicBlock = val;
            changed = true;
        }
    }
    if (data.receiveCallWhileNoSpeakerDetected !== undefined) {
        const val = data.receiveCallWhileNoSpeakerDetected === false;
        if (p.noSpeakerBlock !== val) {
            p.noSpeakerBlock = val;
            changed = true;
        }
    }
    if (changed) savePrefs();
}

async function shouldBlockIncoming() {
    const p = loadPrefs();
    if (p.noMicBlock || p.noSpeakerBlock) {
        const d = await audioDevices();
        if (p.noMicBlock && (!d.mics || d.mics.length === 0)) return true;
        if (p.noSpeakerBlock && (!d.speakers || d.speakers.length === 0)) return true;
    }
    return false;
}

function sendDevicePrefs() {
    const p = loadPrefs();
    if (p.mic) send({ action: 'device', kind: 'mic', id: p.mic });
    if (p.speaker) send({ action: 'device', kind: 'speaker', id: p.speaker });
}

function send(msg) {
    if (client && !client.destroyed) {
        try {
            client.write(JSON.stringify(msg) + '\n');
        } catch (_) {
            /* engine gone */
        }
    }
}

function pushState(state) {
    if (camStartOff && state && !state.camStartOff) state = { ...state, camStartOff: true };
    lastState = state;
    if (win && !win.isDestroyed() && winReady) win.webContents.send('zcall-ui-state', state);
}

function ensureWindow() {
    const { BrowserWindow } = require('electron');
    clearTimeout(closeTimer);
    if (win && !win.isDestroyed()) return win;
    winReady = false;
    win = new BrowserWindow({
        width: VOICE_WIDTH,
        height: VOICE_HEIGHT,
        useContentSize: true,
        resizable: false,
        maximizable: false,
        fullscreenable: false,
        center: true,
        alwaysOnTop: true,
        skipTaskbar: false,
        title: 'Zalo Call',
        backgroundColor: '#000000',
        // Local static page; the only remote content is the avatar image.
        webPreferences: { contextIsolation: false, nodeIntegration: true },
    });
    win.zcallWindow = true; // main.js: closing it ends the call, it does not hide to the tray
    // No menu bar at all: a hidden one comes back when full screen ends (25 px).
    win.removeMenu();
    // The size above counted the (now removed) menu bar in: 25 px too tall without this.
    win.setContentSize(VOICE_WIDTH, VOICE_HEIGHT);
    win.webContents.on('did-finish-load', () => {
        winReady = true;
        win.webContents.send('zcall-ui-language', languageLocale);
        if (lastState) win.webContents.send('zcall-ui-state', lastState);
    });
    // Closing the window during a call ends it.
    win.on('close', () => {
        if (lastState && lastState.phase !== 'ended') send({ action: 'hangup' });
        lastState = null;
    });
    win.on('enter-full-screen', sendFullScreen);
    win.on('leave-full-screen', sendFullScreen);
    let blurTimer = null;
    win.on('blur', () => {
        clearTimeout(blurTimer);
        if (!sharingScreen || compact !== null || compacting || Date.now() - expandedAt < 500)
            return;
        blurTimer = setTimeout(() => {
            if (!win || win.isDestroyed() || !sharingScreen || compact !== null || compacting)
                return;
            setCompact(true).catch((e) =>
                console.error('[zcall-window] compact on blur:', e.message),
            );
        }, 50);
    });
    win.on('focus', () => {
        clearTimeout(blurTimer);
    });
    win.on('closed', () => {
        win = null;
        winReady = false;
        videoMode = false;
        compact = null;
        compacting = false;
        sharingScreen = false;
        clearTimeout(blurTimer);
    });
    // From a file, not a data: URL: WebCodecs (video) needs a secure context.
    win.loadFile(path.join(__dirname, 'ui', 'call.html'), {
        query: { assets: ASSETS_DIR, test: process.env.ZCALL_TEST_VIDEO === '1' ? '1' : '0' },
    });
    return win;
}

// Content size, keeping the window's centre.
function setContent(w, h) {
    const [x, y] = win.getPosition();
    const [cw, ch] = win.getContentSize();
    setBounds({
        x: Math.round(x + (cw - w) / 2),
        y: Math.round(y + (ch - h) / 2),
        width: w,
        height: h,
    });
}

// Video or group call (or its first frame): the 640x400 landscape window.
function enterVideoMode() {
    if (videoMode || !win || win.isDestroyed()) return;
    videoMode = true;
    if (compact) {
        // back to the video size when expanded
        compact = {
            x: Math.round(compact.x + (compact.width - VIDEO_WIDTH) / 2),
            y: Math.round(compact.y + (compact.height - VIDEO_HEIGHT) / 2),
            width: VIDEO_WIDTH,
            height: VIDEO_HEIGHT,
        };
        return;
    }
    setContent(VIDEO_WIDTH, VIDEO_HEIGHT);
    applySizing();
}

// Voice and compact: a fixed size. Video and group: the user's size, the
// title bar's maximize button, full screen (F11, double click, the bar's button).
function applySizing() {
    // Linux: setResizable(false) saves the size limits and setResizable(true)
    // puts them back, so the minimum is cleared before and set after. 1x1, not
    // 0x0: Electron 22 ignores setMinimumSize(0, 0).
    const free = videoMode && !compact;
    win.setMaximizable(free); // macOS / Windows; Linux follows resizable
    win.setFullScreenable(free);
    if (free) {
        win.setResizable(true);
        const [ow, oh] = win.getSize();
        const [cw, ch] = win.getContentSize();
        win.setMinimumSize(VIDEO_MIN_WIDTH + ow - cw, VIDEO_MIN_HEIGHT + oh - ch);
    } else {
        win.setMinimumSize(1, 1);
        win.setResizable(false);
    }
}

function sendFullScreen() {
    if (win && !win.isDestroyed() && winReady)
        win.webContents.send('zcall-ui-fullscreen', win.isFullScreen());
}

// Resolves once the window has left full screen / maximized (or after STATE_WAIT_MS).
function leaveState(isOn, event, leave) {
    if (!isOn()) return Promise.resolve();
    return new Promise((resolve) => {
        const w = win;
        const done = () => {
            clearTimeout(t);
            w.removeListener(event, done);
            resolve();
        };
        const t = setTimeout(done, STATE_WAIT_MS);
        w.once(event, done);
        leave();
    });
}

// Content size at a position from getPosition(). Known issue: under X11 with
// the window manager's title bar, getPosition() gives the content's corner but
// setPosition() places the frame's, so a compact / expand cycle leaves the
// window one title bar (32 px on GNOME) lower; reading the position back on
// 'move' did not fix it reliably.
function setBounds(b) {
    win.setResizable(true);
    win.setContentSize(b.width, b.height);
    win.setResizable(videoMode && !compact);
    win.setPosition(b.x, b.y);
}

// Compact: a small tile in the bottom-right corner of the window's screen,
// so it hides little of a shared screen; expanding restores the bounds.
// A full screen or maximized window leaves that state first and gets it back
// on expand.
// compact: { x, y } outer position, { width, height } content size, of the
// normal window; full / max: its state before.
let compacting = false;
let compactJob = Promise.resolve(); // the last compact / expand, awaited before the screen picker
async function setCompact(on) {
    if (!win || win.isDestroyed() || compacting || !!compact === on) return;
    compacting = true;
    try {
        if (on) {
            const full = win.isFullScreen();
            const max = win.isMaximized();
            await leaveState(
                () => win.isFullScreen(),
                'leave-full-screen',
                () => win.setFullScreen(false),
            );
            if (win.isDestroyed()) return;
            await leaveState(
                () => win.isMaximized(),
                'unmaximize',
                () => win.unmaximize(),
            );
            if (win.isDestroyed()) return;
            const [x, y] = win.getPosition();
            const [width, height] = win.getContentSize();
            compact = { x, y, width, height, full, max };
            applySizing();
            const wa = require('electron').screen.getDisplayMatching(win.getBounds()).workArea;
            win.setResizable(true);
            win.setContentSize(COMPACT_WIDTH, COMPACT_HEIGHT);
            win.setResizable(false);
            const [ow, oh] = win.getSize();
            win.setPosition(
                wa.x + wa.width - ow - COMPACT_MARGIN,
                wa.y + wa.height - oh - COMPACT_MARGIN,
            );
        } else {
            const before = compact;
            compact = null;
            setBounds(before);
            applySizing();
            if (before.max) win.maximize();
            if (before.full) win.setFullScreen(true);
            expandedAt = Date.now();
        }
    } finally {
        compacting = false;
    }
    win.webContents.send('zcall-ui-compact', on);
    win.focus();
}

async function onEngineMessage(m) {
    if (m.type === 'state') {
        // Incoming: the notice in the screen's corner, not the call window.
        if (m.phase === 'incoming') {
            if (await shouldBlockIncoming()) {
                send({ action: 'reject', why: 'no-device' });
                return;
            }
            lastState = m;
            if (!incoming.isOpen()) camStartOff = false;
            incoming.show(m, ASSETS_DIR);
            return;
        }
        if (incoming.isOpen()) {
            incoming.close();
            // Missed or declined before answering: nothing else to show.
            if (m.phase === 'ended') {
                lastState = null;
                camStartOff = false;
                return;
            }
        }
        if (m.phase === 'outgoing' || m.phase === 'ended') {
            camStartOff = false;
            sharingScreen = false;
        }
        const state = camStartOff ? { ...m, camStartOff: true } : m;
        const first = !lastState || lastState.phase === 'ended' || lastState.phase === 'incoming';
        const w = ensureWindow();
        pushState(state);
        w.setTitle('Zalo Call - ' + (m.name || 'Zalo'));
        if (m.video || m.group) enterVideoMode();
        if (first) {
            w.show();
            w.focus();
        }
    } else if (m.type === 'keyframe') {
        if (win && !win.isDestroyed() && winReady) win.webContents.send('zcall-ui-keyframe');
    } else if (m.type === 'speaking') {
        if (win && !win.isDestroyed() && winReady) win.webContents.send('zcall-ui-speaking', m);
    } else if (m.type === 'micLevel') {
        if (win && !win.isDestroyed() && winReady)
            win.webContents.send('zcall-ui-mic-level', m.level);
    } else if (m.type === 'video') {
        if (!win || win.isDestroyed() || !winReady || !lastState || lastState.phase !== 'connected')
            return;
        enterVideoMode();
        win.webContents.send('zcall-ui-video', m);
    } else if (m.type === 'close') {
        camStartOff = false;
        if (incoming.isOpen()) incoming.close();
        if (!win || win.isDestroyed()) {
            lastState = null;
            return;
        }
        pushState({
            ...lastState,
            phase: 'ended',
            statusCode: m.statusCode || 'ended',
            statusParams: m.statusParams || {},
        });
        closeTimer = setTimeout(() => {
            lastState = null;
            if (win && !win.isDestroyed()) win.destroy();
        }, CLOSE_DELAY_MS);
    }
}

// Control lines are JSON. A video frame is {type:'video', bin:N} plus the
// next N bytes, which stay binary (setEncoding would turn them into text).
function readEngineMessages(state, chunk, token) {
    const piece = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    state.buf = state.buf.length ? Buffer.concat([state.buf, piece]) : piece;
    const messages = [];
    let authed = false;
    for (;;) {
        if (state.pending) {
            if (state.buf.length < state.pending.bin) break;
            const n = state.pending.bin;
            const m = state.pending;
            m.data = Buffer.from(state.buf.subarray(0, n));
            delete m.bin;
            state.buf = state.buf.subarray(n);
            state.pending = null;
            messages.push(m);
            continue;
        }
        const i = state.buf.indexOf(0x0a);
        if (i < 0) break;
        const line = state.buf.subarray(0, i).toString('utf8');
        state.buf = state.buf.subarray(i + 1);
        if (!state.authed) {
            if (line !== token) return { messages, authed, fatal: true };
            state.authed = true;
            authed = true;
            continue;
        }
        let m;
        try {
            m = JSON.parse(line);
        } catch (_) {
            continue;
        }
        if (
            m &&
            m.type === 'video' &&
            Number.isInteger(m.bin) &&
            m.bin > 0 &&
            m.bin <= 8 * 1024 * 1024
        ) {
            state.pending = m;
            continue;
        }
        messages.push(m);
    }
    return { messages, authed, fatal: false };
}

function onConnection(sock) {
    const token = process.env.ZCALL_UI_TOKEN;
    const state = { buf: Buffer.alloc(0), pending: null, authed: false };
    sock.on('data', (d) => {
        const r = readEngineMessages(state, d, token);
        if (r.fatal) {
            sock.destroy();
            return;
        }
        if (r.authed) {
            if (client && client !== sock) client.destroy(); // engine restarted
            client = sock;
            sendDevicePrefs();
        }
        for (const m of r.messages) onEngineMessage(m);
    });
    sock.on('error', () => {});
    sock.on('close', () => {
        if (client !== sock) return;
        client = null;
        // Engine died mid-call: do not leave a dead window around.
        if (lastState) onEngineMessage({ type: 'close', statusCode: 'disconnected' });
    });
}

/** Opens the socket and exports ZCALL_UI_PORT / ZCALL_UI_TOKEN. Call before the engine starts. */
function start() {
    if (server) return;
    const { ipcMain, app } = require('electron');
    const soundStore = createStore(app.getPath('userData'));
    const soundPages = ['call.html', 'incoming.html'].map(
        (file) => pathToFileURL(path.join(__dirname, 'ui', file)).href,
    );
    ipcMain.handle('zcall-ui-sounds', (event) => {
        const frame = event.senderFrame;
        if (
            !frame ||
            frame !== event.sender.mainFrame ||
            !soundPages.includes(frame.url.split(/[?#]/)[0])
        ) {
            throw new Error('Call sound request was rejected.');
        }
        return soundStore.soundUrls();
    });
    process.env.ZCALL_UI_TOKEN = crypto.randomBytes(16).toString('hex');
    server = net.createServer(onConnection);
    server.on('error', (e) => console.error('[zcall-window]', e.message));
    server.listen(0, '127.0.0.1', () => {
        process.env.ZCALL_UI_PORT = String(server.address().port);
    });
    ipcMain.handle('zcall-ui-devices', () => audioDevices());
    ipcMain.on('call-send-to-native', async (event, msg) => {
        if (!msg || typeof msg !== 'object') return;
        if (msg.command === 'listDevice') {
            if (!msg.data) {
                event.sender.send(
                    'call-response-listDevice',
                    await getZaloDeviceList(event.sender),
                );
            } else {
                updateDevicesFromZalo(msg.data);
            }
        } else if (msg.command === 'advancedOptions') {
            updateAdvancedOptionsFromZalo(msg.data);
        } else if (msg.command === 'init' && msg.data) {
            updateDevicesFromZalo(msg.data);
            updateAdvancedOptionsFromZalo(msg.data);
        }
    });
    // On X11, enumerate running windows (excluding the call window itself) for the share menu.
    ipcMain.handle('zcall-ui-x11-windows', async () => {
        const isWayland = (process.env.XDG_SESSION_TYPE || '').trim().toLowerCase() === 'wayland';
        if (isWayland) return null;
        const { desktopCapturer } = require('electron');
        const callWinId =
            win && !win.isDestroyed() && typeof win.getMediaSourceId === 'function'
                ? win.getMediaSourceId()
                : null;
        const callTitle = win && !win.isDestroyed() ? win.getTitle() : '';
        try {
            const sources = await desktopCapturer.getSources({
                types: ['window'],
                thumbnailSize: { width: 0, height: 0 },
            });
            return sources
                .filter((s) => {
                    if (!s.id.startsWith('window:')) return false;
                    if (callWinId && s.id === callWinId) return false;
                    if (callTitle && s.name === callTitle) return false;
                    if (!s.name || !s.name.trim()) return false;
                    return true;
                })
                .map((s) => ({ id: s.id, label: s.name }));
        } catch (_) {
            return [];
        }
    });
    // The screen / window to share. With PipeWire capture (Wayland, see zcall.configure)
    // this asks the desktop's portal, which lets the user pick one.
    ipcMain.handle('zcall-ui-screen-source', async (_e, preferredId) => {
        sharingScreen = true;
        await compactJob; // out of full screen and compact before the portal's dialog opens
        const { desktopCapturer } = require('electron');
        if (
            typeof preferredId === 'string' &&
            preferredId.startsWith('window:') &&
            preferredId !== 'window:select'
        ) {
            return preferredId;
        }
        if (preferredId === 'window:select') {
            const callWinId =
                win && !win.isDestroyed() && typeof win.getMediaSourceId === 'function'
                    ? win.getMediaSourceId()
                    : null;
            const callTitle = win && !win.isDestroyed() ? win.getTitle() : '';
            const sources = await desktopCapturer.getSources({
                types: ['window'],
                thumbnailSize: { width: 0, height: 0 },
            });
            const s =
                sources.find(
                    (x) =>
                        x.id.startsWith('window:') &&
                        x.id !== callWinId &&
                        (!callTitle || x.name !== callTitle),
                ) || sources[0];
            return s ? s.id : 'window:0:0';
        }
        const sources = await desktopCapturer.getSources({
            types: ['screen'],
            thumbnailSize: { width: 0, height: 0 },
        });
        const s = sources.find((x) => x.id.startsWith('screen:')) || sources[0];
        return s ? s.id : preferredId || 'screen:0:0';
    });
    // Compact / expand, from the page. Picking the screen to share happens with
    // the window compact and focused: GNOME puts the portal's dialog right under
    // the focused window, so above Zalo's main window (see ui/call.js).
    ipcMain.on('zcall-ui-window', (_e, op) => {
        if (!win || win.isDestroyed()) return;
        if (op === 'compact' || op === 'expand') {
            if (win.isMinimized()) win.restore();
            win.show();
            compactJob = setCompact(op === 'compact').catch((e) =>
                console.error('[zcall-window] compact:', e.message),
            );
        } else if (op === 'fullscreen') {
            // toggle, video / group only
            if (videoMode && !compact && !compacting) win.setFullScreen(!win.isFullScreen());
        } else if (op === 'leave-fullscreen') {
            if (win.isFullScreen()) win.setFullScreen(false);
        }
    });
    // The notice's answer: accept, maybe with the camera off; the call window opens with the next state.
    ipcMain.on('zcall-incoming-answer', (_e, opts) => {
        camStartOff = !!(opts && opts.camStartOff);
        send({ action: 'accept', camStartOff });
    });
    ipcMain.on('zcall-ui-action', (_e, action) => {
        if (!action || typeof action.action !== 'string') return;
        if (action.action === 'videoFrame') {
            send(action);
            return;
        } // hot path
        if (action.action === 'screen') sharingScreen = !!action.on;
        if (action.action === 'device') {
            const p = loadPrefs();
            if (action.kind === 'camera') {
                p.camera = action.id
                    ? { id: String(action.id), label: String(action.label || '') }
                    : null;
                savePrefs();
                return;
            }
            if (action.kind !== 'mic' && action.kind !== 'speaker') return;
            p[action.kind] = typeof action.id === 'string' ? action.id : '';
            savePrefs();
            send({ action: 'device', kind: action.kind, id: p[action.kind] });
            return;
        }
        if (lastState && (action.action === 'mute' || action.action === 'speaker')) {
            lastState = {
                ...lastState,
                [action.action === 'mute' ? 'muted' : 'speakerOff']: !!action.on,
            };
            pushState(lastState);
        }
        send(action);
    });
}

function setLocale(locale) {
    if (locale !== 'vi' && locale !== 'en') return false;
    languageLocale = locale;
    incoming.setLocale(locale);
    if (win && !win.isDestroyed() && winReady) win.webContents.send('zcall-ui-language', locale);
    return true;
}

function stop() {
    if (win && !win.isDestroyed()) win.destroy();
    incoming.close();
    if (server) server.close();
    server = null;
}

module.exports = { start, stop, setLocale, readEngineMessages };
