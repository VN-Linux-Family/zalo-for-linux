// @ts-nocheck
'use strict';
const test = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const { ROOT: root } = require('../scripts/utils/paths');
const rtpTests = fs.readFileSync(
    path.join(root, 'native/engines/zcall/src/tests/protocol/rtp.rs'),
    'utf8',
);
const mediaTests = fs.readFileSync(
    path.join(root, 'native/engines/zcall/src/tests/media/video_transport.rs'),
    'utf8',
);

test('Rust RTP tests cover the group audio wire layout and group video transport', () => {
    assert.match(rtpTests, /group_audio_header_matches_phone_layout_without_transport_cc/);
    assert.match(rtpTests, /group_video_header_matches_short_sfu_extension_layout/);
    assert.match(mediaTests, /group_camera_uses_sfu_rtp_header_and_announces_quality_layers/);
    assert.match(mediaTests, /group_camera_media_is_bidirectional_and_reports_remote_ssrc/);
});

test('group audio uses no-sequence SRTP where configured', () => {
    const media = fs.readFileSync(path.join(root, 'native/engines/zcall/src/media/mod.rs'), 'utf8');
    assert.match(media, /build_group_audio_rtp_header/);
    assert.match(media, /if is_group && audio_no_seq\s*\{\s*protect_rtp_no_seq/s);
    assert.match(media, /group_audio_no_seq/);
});
