// @ts-nocheck
'use strict';
const test = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const { ROOT: root } = require('../scripts/utils/paths');
const cryptoTests = fs.readFileSync(
    path.join(root, 'native/engines/zcall/src/tests/crypto/srtp.rs'),
    'utf8',
);
const mediaTests = fs.readFileSync(
    path.join(root, 'native/engines/zcall/src/tests/media/video_transport.rs'),
    'utf8',
);
const media = fs.readFileSync(path.join(root, 'native/engines/zcall/src/media/mod.rs'), 'utf8');
const crypto = fs.readFileSync(path.join(root, 'native/engines/zcall/src/crypto/srtp.rs'), 'utf8');

test('Rust SRTP tests cover no-sequence wire compatibility and IV behavior', () => {
    assert.match(
        cryptoTests,
        /group_no_seq_matches_upstream_node_wire_vector_without_authentication_tag/,
    );
    assert.match(cryptoTests, /group_no_seq_uses_ssrc_but_not_rtp_sequence_for_the_packet_iv/);
    assert.match(crypto, /pub fn protect_rtp_no_seq\s*\(/);
    assert.match(crypto, /pub fn unprotect_rtp_no_seq\s*\(/);
});

test('group camera and screen share use the native SRTP transport', () => {
    assert.match(mediaTests, /group_camera_media_is_bidirectional_and_reports_remote_ssrc/);
    assert.match(mediaTests, /remote_group_share_no_seq_is_decrypted_with_camera_group_srtp_keys/);
    assert.match(media, /protect_rtp_no_seq\(/);
});
