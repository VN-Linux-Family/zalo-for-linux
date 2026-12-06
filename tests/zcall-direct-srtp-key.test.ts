'use strict';
const test = require('node:test');
const assert = require('node:assert');
const {
    sessionKeys,
    masterFromSessId,
    protectRtp,
    unprotectRtp,
} = require('../native/engines/zcall/native-engine/srtp-aes');
const { ZrtcMediaBackend } = require('../native/engines/zcall/native-engine/backends/zrtc-media');
const { EngineCore } = require('../native/engines/zcall/native-engine/engine-core');

const srtpKey = '0123456789abcdef0123456789abcd';
const sessId = 'zzzzzzzzzzzzzzzzzzzzzzzzzzzzzz-session-token';
const cfgKeys = sessionKeys(masterFromSessId(srtpKey));
const sessKeys = sessionKeys(masterFromSessId(sessId));

function sampleRtpHeader(seq = 1, ssrc = 0x11223344) {
    const h = Buffer.alloc(12);
    h[0] = 0x80;
    h[1] = 112;
    h.writeUInt16BE(seq, 2);
    h.writeUInt32BE(320, 4);
    h.writeUInt32BE(ssrc, 8);
    return h;
}

test('direct call uses zrtc_config.srtpKey when 30+ bytes', () => {
    const b = new ZrtcMediaBackend({ log: () => {} });
    b.onNegotiated({
        group: false,
        servers: [],
        config: { srtpMode: 1, srtpKey },
        srtpMode: 1,
        sessId,
    });
    assert.strictEqual(b.plainMedia, false);
    assert.deepStrictEqual(b.srtpContext, cfgKeys);

    const hdr = sampleRtpHeader(42, 0x07642455);
    const pktCfg = protectRtp(hdr, Buffer.from('opus'), cfgKeys, 42, 0x07642455, 0);
    const pktSess = protectRtp(hdr, Buffer.from('opus'), sessKeys, 42, 0x07642455, 0);
    assert.strictEqual(unprotectRtp(pktCfg, b.srtpContext, 0)?.opus.toString(), 'opus');
    assert.strictEqual(unprotectRtp(pktSess, b.srtpContext, 0), null);
});

test('direct call falls back to sessId when srtpKey is empty or shorter than 30 bytes', () => {
    for (const key of ['', undefined, 'short-key']) {
        const b = new ZrtcMediaBackend({ log: () => {} });
        b.onNegotiated({
            group: false,
            servers: [],
            config: key === undefined ? { srtpMode: 1 } : { srtpMode: 1, srtpKey: key },
            srtpMode: 1,
            sessId,
        });
        assert.strictEqual(b.plainMedia, false);
        assert.deepStrictEqual(b.srtpContext, sessKeys);
    }
});

test('group call keeps using config.srtpKey only and falls back to plain RTP when empty', () => {
    const withKey = new ZrtcMediaBackend({ log: () => {} });
    withKey.onNegotiated({
        group: true,
        servers: [],
        config: { srtpMode: 1, srtpKey },
        srtpMode: 1,
        sessId,
    });
    assert.strictEqual(withKey.plainMedia, false);
    assert.deepStrictEqual(withKey.srtpContext, cfgKeys);

    const noKey = new ZrtcMediaBackend({ log: () => {} });
    noKey.onNegotiated({
        group: true,
        servers: [],
        config: { srtpMode: 1, srtpKey: '' },
        srtpMode: 1,
        sessId,
    });
    assert.strictEqual(noKey.plainMedia, true);
    assert.strictEqual(noKey.srtpContext, null);
});

test('EngineCore passes zrtc_config.srtpKey on both outgoing and incoming calls', () => {
    const outMedia = new ZrtcMediaBackend({ log: () => {}, sendUdp: false });
    outMedia.prepare = () => Promise.resolve(null);
    const outCore = new EngineCore({ emit: () => {}, media: outMedia, group: true });
    outCore.onZaloFrame({
        type: 'request',
        command: 'makeCall',
        data: { partner: [{ id: '111', name: 'Peer' }], type: 3 },
    });
    outCore.onZaloFrame({
        type: 'recvSignal',
        command: 401,
        data: {
            status: 0,
            fromId: 100,
            toId: 200,
            sessId,
            servers: [{ rtpaddr: '192.0.2.1:4200', rtcpaddr: '192.0.2.1:4200' }],
            zrtc_config: { srtpMode: 1, srtpKey },
        },
    });
    assert.deepStrictEqual(outMedia.srtpContext, cfgKeys);
    assert.strictEqual(outMedia.params.sessId, sessId);

    let acceptFn = null;
    const inMedia = new ZrtcMediaBackend({ log: () => {}, sendUdp: false });
    inMedia.prepare = () => Promise.resolve(null);
    const ui = {
        open() {},
        status() {},
        close() {},
        onHangup() {},
        incoming(_o, acc) {
            acceptFn = acc;
        },
    };
    const inCore = new EngineCore({ emit: () => {}, media: inMedia, ui, group: true });
    inCore.onZaloFrame({
        type: 'control',
        data: {
            act: 'request',
            data: {
                callId: 12345,
                uidN: '111',
                uidFrom: 200,
                uidTo: 100,
                session: sessId,
                rtpAddress: '192.0.2.1:4200',
                rtcpAddress: '192.0.2.1:4200',
                params: JSON.stringify({
                    Dname: 'Peer',
                    extendData: JSON.stringify({ callType: 1, p2p: [] }),
                    zrtc_config: { srtpMode: 1, srtpKey },
                }),
            },
        },
    });
    assert.ok(acceptFn);
    acceptFn(false);
    assert.deepStrictEqual(inMedia.srtpContext, cfgKeys);
    assert.strictEqual(inMedia.params.sessId, sessId);
});
