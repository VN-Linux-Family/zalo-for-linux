'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');

const { normalizeDeepLink, prepareArguments } = require('../plugins/deep-link');

describe('deep-link normalization', () => {
    it('canonicalizes conversation links for all terms', () => {
        assert.equal(
            normalizeDeepLink('zalo://conversation?phone=+84900000000'),
            'zalo://conversation/?phone=+84900000000',
        );
        assert.equal(
            normalizeDeepLink('zalo://conversation/?username=nguyen'),
            'zalo://conversation/?username=nguyen',
        );
        assert.equal(
            normalizeDeepLink('zalo://conversation/?id=1234567890'),
            'zalo://conversation/?id=1234567890',
        );
    });

    it('maps bare phone and username links into the conversation flow', () => {
        assert.equal(
            normalizeDeepLink('zalo://phone/+84900000000'),
            'zalo://zalo.me/phone/84900000000',
        );
        assert.equal(
            normalizeDeepLink('zalo://username/nguyen'),
            'zalo://conversation/?username=nguyen',
        );
    });

    it('canonicalizes hosted group, alias, phone, and creategroup links', () => {
        assert.equal(normalizeDeepLink('zalo://zalo.me/g/abc123'), 'zalo://zalo.me/g/abc123');
        assert.equal(
            normalizeDeepLink('zalo://zalo.me/alias/nguyen'),
            'zalo://zalo.me/alias/nguyen',
        );
        assert.equal(normalizeDeepLink('zalo://zalo.me/phone/+849'), 'zalo://zalo.me/phone/849');
        assert.equal(normalizeDeepLink('zalo://zalo.me/creategroup'), 'zalo://zalo.me/creategroup');
    });

    it('accepts the "=" separator used by the in-app link opener', () => {
        assert.equal(normalizeDeepLink('zalo://zalo.me/g=abc123'), 'zalo://zalo.me/g/abc123');
        assert.equal(
            normalizeDeepLink('https://zalo.me/alias=nguyen'),
            'zalo://zalo.me/alias/nguyen',
        );
    });

    it('turns numeric profile links into the phone flow', () => {
        assert.equal(normalizeDeepLink('zalo://zalo.me/12345678'), 'zalo://zalo.me/phone/12345678');
        assert.equal(
            normalizeDeepLink('https://zalo.me/1234567890123'),
            'zalo://zalo.me/phone/1234567890123',
        );
    });

    it('accepts https, chat, and zaloapp hosts and keeps query plus hash', () => {
        assert.equal(
            normalizeDeepLink('https://chat.zalo.me/g/abc?fbclid=x#top'),
            'zalo://zalo.me/g/abc?fbclid=x#top',
        );
        assert.equal(normalizeDeepLink('http://zaloapp.com/phone/849'), 'zalo://zalo.me/phone/849');
        assert.equal(
            normalizeDeepLink('zalo://zaloapp.com/alias/nguyen'),
            'zalo://zalo.me/alias/nguyen',
        );
    });

    it('collapses duplicate slashes and ignores unknown paths', () => {
        assert.equal(normalizeDeepLink('zalo://zalo.me//g/abc'), 'zalo://zalo.me/g/abc');
        for (const value of [
            'zalo://zalo.me/',
            'zalo://zalo.me/g/',
            'zalo://zalo.me/username/nguyen',
            'zalo://zalo.me/1234567',
            'zalo://zalo.me/12345678901234',
            'zalo://admin-action?data=x&sig=y',
            'zalo://settings',
            'https://example.com/g/abc',
            'not a url',
            '',
            null,
        ]) {
            assert.equal(normalizeDeepLink(value), null, String(value));
        }
    });
});

describe('deep-link argument preparation', () => {
    it('inserts -- before a cold-start URL and canonicalizes it', () => {
        const args = ['/opt/zalo/zalo', 'https://zalo.me/g/abc'];
        assert.equal(prepareArguments(args), 'zalo://zalo.me/g/abc');
        assert.deepEqual(args, ['/opt/zalo/zalo', '--', 'zalo://zalo.me/g/abc']);
    });

    it('does not add a second -- when Zalo already supplied one', () => {
        const args = ['zalo.exe', '--', 'zalo://zalo.me/g=abc'];
        assert.equal(prepareArguments(args), 'zalo://zalo.me/g/abc');
        assert.deepEqual(args, ['zalo.exe', '--', 'zalo://zalo.me/g/abc']);
    });

    it('rewrites in place when the URL follows other positional arguments', () => {
        const args = ['zalo', '--flag', 'https://zalo.me/12345678', 'tail'];
        assert.equal(prepareArguments(args), 'zalo://zalo.me/phone/12345678');
        assert.deepEqual(args, ['zalo', '--flag', '--', 'zalo://zalo.me/phone/12345678', 'tail']);
    });

    it('leaves an ordinary command line untouched', () => {
        const args = ['zalo', '--hidden'];
        assert.equal(prepareArguments(args), null);
        assert.deepEqual(args, ['zalo', '--hidden']);
    });

    it('rejects non-array input', () => {
        assert.equal(prepareArguments(undefined), null);
    });
});
