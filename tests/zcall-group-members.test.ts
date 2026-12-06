'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { EngineCore } = require('../native/engines/zcall/native-engine/engine-core');

const OURS = 301282879;
const A = 178378456;
const B = 179658303;

// Our outgoing group call, as far as the member list goes: makeCall with the
// invitees under their Zalo ids, then 12434 with the UIDs being rung.
function outgoing(partners) {
    const lists = [];
    const ui = {
        open() {},
        status() {},
        close() {},
        onHangup() {},
        incoming() {},
        members(list) {
            lists.push(list);
        },
    };
    const engine = new EngineCore({ emit() {}, log() {}, ui, group: true });
    engine._groupOutgoing({
        type: 5,
        groupInfo: { id: '462704475', name: 'Nhóm' },
        partner: partners,
    });
    // 12433 answered: our UID is the host's.
    engine.call.localUid = OURS;
    engine.call.hostCall = OURS;
    const tiles = () => lists[lists.length - 1].map((m) => `${m.src}:${m.state}`).sort();
    return { engine, tiles };
}

const TWO = [
    { id: '1111111111111111111', name: 'An', avatar: 'a.jpg' },
    { id: '2222222222222222222', name: 'Bình', avatar: 'b.jpg' },
];

test('3-person call: the invitees become their UIDs, no extra tiles', () => {
    const { engine, tiles } = outgoing(TWO);
    assert.deepEqual(tiles(), ['1111111111111111111:calling', '2222222222222222222:calling']);

    engine._onRecvSignal('12434', {
        data: JSON.stringify({ toId: [B, A], hostCall: OURS, receiverId: OURS }),
    });
    assert.deepEqual(tiles(), [`${A}:calling`, `${B}:calling`]);

    // As in the log of 2026-11-28: ring, then the room grows to both members.
    engine._onGroupControl('group_ring_ring', { id: engine.call.callId, fromId: A });
    engine._groupRoster([0, A, OURS].filter((u) => u && u !== OURS));
    engine._groupRoster([0, B, A, OURS].filter((u) => u && u !== OURS));
    assert.deepEqual(tiles(), [`${A}:incall`, `${B}:incall`]);
});

test('no tile for 0 or for ourselves', () => {
    const { engine, tiles } = outgoing(TWO);
    engine._onRecvSignal('12434', { data: JSON.stringify({ toId: [B, A, OURS, 0] }) });
    engine._onGroupControl('group_broadcast', {
        id: engine.call.callId,
        userId: OURS,
        callState: 3,
    });
    engine._onGroupControl('group_ring_ring', { id: engine.call.callId, fromId: 0 });
    engine._groupMemberIn(OURS);
    assert.deepEqual(tiles(), [`${A}:calling`, `${B}:calling`]);
});

test("without 12434, each member who shows up takes an invitee's place", () => {
    const { engine, tiles } = outgoing(TWO);
    engine._groupRoster([A]);
    assert.equal(tiles().length, 2);
    assert.ok(tiles().includes(`${A}:incall`));
    engine._groupRoster([A, B]);
    assert.deepEqual(tiles(), [`${A}:incall`, `${B}:incall`]);
    // With two invitees there is no telling whose name a UID has.
    assert.equal(engine.call.members.get(A).name, '');
});

test('a single invitee keeps the name and avatar', () => {
    const { engine } = outgoing([TWO[0]]);
    engine._onRecvSignal('12434', { data: JSON.stringify({ toId: [B] }) });
    assert.equal(engine.call.members.get(B).name, 'An');
    assert.equal(engine.call.members.get(B).avatar, 'a.jpg');
    engine._groupRoster([B]);
    assert.equal(engine.call.members.get(B).name, 'An');
    assert.equal(engine.call.members.size, 1);
});

// 12433 lists the UIDs rung (toId) next to the Zalo ids we invited (noise).
const names = (engine) => [A, B].map((u) => (engine.call.members.get(u) || {}).name);

test('two invitees get their names from 12433 (noise in the order of toId)', () => {
    const { engine } = outgoing(TWO);
    engine._groupInviteMap({ toId: [B, A], noise: [TWO[1].id, TWO[0].id] });
    engine._onRecvSignal('12434', { data: JSON.stringify({ toId: [B, A] }) });
    assert.deepEqual(names(engine), ['An', 'Bình']);
    assert.equal(engine.call.members.get(A).avatar, 'a.jpg');
    engine._groupRoster([A, B]);
    assert.deepEqual(names(engine), ['An', 'Bình']);
});

test('noise as a JSON string or a map works too', () => {
    for (const noise of [
        JSON.stringify([TWO[1].id, TWO[0].id]),
        { [B]: TWO[1].id, [A]: TWO[0].id },
        { [TWO[1].id]: B, [TWO[0].id]: A },
    ]) {
        const { engine } = outgoing(TWO);
        engine._groupInviteMap({ toId: JSON.stringify([B, A]), noise });
        engine._onRecvSignal('12434', { data: JSON.stringify({ toId: [B, A] }) });
        assert.deepEqual(names(engine), ['An', 'Bình']);
    }
});

test('without 12434 the members who show up still get their names', () => {
    const { engine, tiles } = outgoing(TWO);
    engine._groupInviteMap({ toId: [B, A], noise: [TWO[1].id, TWO[0].id] });
    engine._groupRoster([A, B]);
    assert.deepEqual(tiles(), [`${A}:incall`, `${B}:incall`]);
    assert.deepEqual(names(engine), ['An', 'Bình']);
});

test('noise that does not line up with toId leaves the names out', () => {
    const { engine } = outgoing(TWO);
    engine._groupInviteMap({ toId: [B, A], noise: [TWO[1].id] });
    engine._onRecvSignal('12434', { data: JSON.stringify({ toId: [B, A] }) });
    assert.deepEqual(names(engine), ['', '']);
});
