'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const root = path.join(__dirname, '..');
const engineTests = fs.readFileSync(path.join(root, 'native/engines/zcall/src/tests/engine.rs'), 'utf8');
const engine = fs.readFileSync(path.join(root, 'native/engines/zcall/src/engine/mod.rs'), 'utf8');

test('Rust group-call tests cover invitee identity mapping and member lifecycle', () => {
  for (const name of [
    'group_12433_pairs_each_invitee_name_and_avatar_with_its_sfu_uid',
    'group_control_uid_rekeys_the_only_invitee_without_a_ghost_member',
    'group_two_invitees_do_not_duplicate_uid_members_with_named_placeholders',
    'group_roster_does_not_guess_multiple_invitee_identity_from_order',
    'group_sfu_roster_adds_members_and_removes_departed_members',
  ]) assert.ok(engineTests.includes(`fn ${name}`), `missing Rust regression test: ${name}`);
  assert.match(engine, /fn group_invitee_pairs\(/);
});
