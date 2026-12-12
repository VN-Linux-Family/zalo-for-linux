// @ts-nocheck
'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { ROOT: root } = require('../scripts/utils/paths');
const engineTests = fs.readFileSync(
    path.join(root, 'native/engines/zcall/src/tests/engine.rs'),
    'utf8',
);
const engine = fs.readFileSync(path.join(root, 'native/engines/zcall/src/engine/mod.rs'), 'utf8');

test('Rust group-call tests cover invitee identity mapping and member lifecycle', () => {
    for (const name of [
        'group_12433_pairs_each_invitee_name_and_avatar_with_its_sfu_uid',
        'group_control_uid_rekeys_the_only_invitee_without_a_ghost_member',
        'group_two_invitees_do_not_duplicate_uid_members_with_named_placeholders',
        'group_roster_does_not_guess_multiple_invitee_identity_from_order',
        'group_sfu_roster_adds_members_and_removes_departed_members',
    ])
        assert.ok(engineTests.includes(`fn ${name}`), `missing Rust regression test: ${name}`);
    assert.match(engine, /fn group_invitee_pairs\(/);
});

test('host invite, moderation, roster refresh and member states are wired end to end', () => {
    for (const name of [
        'host_invites_through_zalo_picker_and_sends_group_add_user',
        'group_member_states_follow_server_control_events',
        'host_mutes_and_removes_members_with_broadcast_state',
        'group_state_answer_refreshes_the_room_roster',
        'remote_group_share_start_and_stop_update_the_share_uid',
        'host_ending_the_room_finishes_every_connected_member',
    ])
        assert.ok(engineTests.includes(`fn ${name}`), `missing Rust regression test: ${name}`);
    assert.match(engine, /fn group_invite_members\(/);
    assert.match(engine, /fn group_add_users\(/);
    assert.match(engine, /fn group_moderate\(/);
    assert.match(engine, /fn group_state_updated\(/);
    assert.match(engine, /fn group_send_join\(/);
    const callJs = fs.readFileSync(path.join(root, 'plugins/zcall/ui/call.ts'), 'utf8');
    const callHtml = fs.readFileSync(path.join(root, 'plugins/zcall/ui/call.html'), 'utf8');
    const locale = fs.readFileSync(path.join(root, 'plugins/zcall/ui/locale.json'), 'utf8');
    assert.match(callJs, /inviteMembers/);
    assert.match(callJs, /muteMember/);
    assert.match(callJs, /removeMember/);
    assert.match(callJs, /m\.uid !== undefined \? m\.uid : m\.src/);
    assert.match(callJs, /lastFrameAt = Date\.now\(\)/);
    assert.match(callJs, /scheduleVideoOnlyDrop/);
    assert.match(callHtml, /id="invite"/);
    for (const key of ['addMember', 'muteMember', 'unmuteMember', 'removeMember', 'notPickup']) {
        assert.ok(locale.includes(`"zcall.${key}"`), `missing locale key: ${key}`);
    }
});
