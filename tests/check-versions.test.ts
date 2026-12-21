'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const checkVersions = require('../scripts/check-versions');

const COMPLETE_ASSETS = [
    'Zalo-26.12.10+ZaDark-26.3-e4dba2b-x86_64.AppImage',
    'Zalo-26.12.10+ZaDark-26.3-e4dba2b-aarch64.AppImage',
    'Zalo-26.12.10-Original-e4dba2b-x86_64.AppImage',
    'Zalo-26.12.10-Original-e4dba2b-aarch64.AppImage',
];

function releaseWithNames(names) {
    return [{ assets: names.map((name) => ({ name })) }];
}

function mockHttpsGet(responses) {
    const optionsList = [];
    const get = (options, callback) => {
        const index = optionsList.length;
        optionsList.push(options);
        const request = new EventEmitter();
        request.setTimeout = () => {};
        request.destroy = () => {};
        request.end = () => {
            setImmediate(() => {
                const item = responses[index];
                if (!item) {
                    request.emit('error', new Error('unexpected request'));
                    return;
                }
                if (item.error) {
                    request.emit('error', item.error);
                    return;
                }
                const response = new EventEmitter();
                response.statusCode = item.statusCode || 200;
                callback(response);
                if (item.body !== undefined) {
                    const raw =
                        typeof item.body === 'string' ? item.body : JSON.stringify(item.body);
                    response.emit('data', Buffer.from(raw));
                }
                response.emit('end');
            });
        };
        return request;
    };
    return { get, optionsList };
}

describe('check-versions release combinations', () => {
    it('accepts only releases with both variants and both architectures', () => {
        assert.deepEqual(
            checkVersions.extractCompleteCombinations(releaseWithNames(COMPLETE_ASSETS)),
            ['26.12.10+26.3+e4dba2b'],
        );

        for (const missing of COMPLETE_ASSETS) {
            const names = COMPLETE_ASSETS.filter((name) => name !== missing);
            assert.deepEqual(
                checkVersions.extractCompleteCombinations(releaseWithNames(names)),
                [],
                `missing ${missing} must not count as an existing combination`,
            );
        }
    });

    it('ignores zsync assets, unknown names and releases without an assets array', () => {
        const names = [...COMPLETE_ASSETS, ...COMPLETE_ASSETS.map((name) => `${name}.zsync`)];
        const releases = [
            null,
            {},
            { assets: 'not-an-array' },
            {
                assets: [
                    { name: 'other.bin' },
                    { name: 'Zalo-26.12.10+ZaDark-26.3-e4dba2b-riscv64.AppImage' },
                ],
            },
            ...releaseWithNames(names),
        ];
        assert.deepEqual(checkVersions.extractCompleteCombinations(releases), [
            '26.12.10+26.3+e4dba2b',
        ]);
    });

    it('authenticates and paginates release requests', async () => {
        const pageOne = Array.from({ length: 100 }, (_, id) => ({ id }));
        const pageTwo = [{ id: 100 }];
        const { get, optionsList } = mockHttpsGet([
            { statusCode: 200, body: pageOne },
            { statusCode: 200, body: pageTwo },
        ]);
        const previousToken = process.env.GH_TOKEN;
        process.env.GH_TOKEN = 'test-token';
        try {
            const releases = await checkVersions.fetchReleasePages({
                get,
                repository: 'doandat943/zalo-for-linux',
                sleepFn: async () => {},
            });
            assert.equal(releases.length, 101);
            assert.equal(optionsList.length, 2);
            assert.equal(optionsList[0].headers.Authorization, 'Bearer test-token');
            assert.match(optionsList[0].path, /\/releases\?per_page=100&page=1$/);
            assert.match(optionsList[1].path, /\/releases\?per_page=100&page=2$/);
        } finally {
            if (previousToken === undefined) delete process.env.GH_TOKEN;
            else process.env.GH_TOKEN = previousToken;
        }
    });

    it('fails closed on HTTP errors without retrying auth failures', async () => {
        const { get, optionsList } = mockHttpsGet([
            { statusCode: 403, body: { message: 'API rate limit exceeded' } },
        ]);
        await assert.rejects(
            checkVersions.fetchReleasePages({
                get,
                repository: 'doandat943/zalo-for-linux',
                headers: {},
                sleepFn: async () => {},
                retryDelays: [1000, 2000],
            }),
            /GitHub releases API failed: HTTP 403 API rate limit exceeded/,
        );
        assert.equal(optionsList.length, 1);
    });

    it('rejects non-array 200 responses and retries transient network errors', async () => {
        const invalid = mockHttpsGet([{ statusCode: 200, body: { message: 'not an array' } }]);
        await assert.rejects(
            checkVersions.fetchReleasePages({
                get: invalid.get,
                repository: 'doandat943/zalo-for-linux',
                headers: {},
                sleepFn: async () => {},
            }),
            /non-array response/,
        );
        assert.equal(invalid.optionsList.length, 1);

        const transient = mockHttpsGet([
            { error: new Error('ECONNRESET') },
            { statusCode: 200, body: [] },
        ]);
        const sleeps = [];
        const releases = await checkVersions.fetchReleasePages({
            get: transient.get,
            repository: 'doandat943/zalo-for-linux',
            headers: {},
            sleepFn: async (ms) => sleeps.push(ms),
        });
        assert.deepEqual(releases, []);
        assert.equal(transient.optionsList.length, 2);
        assert.deepEqual(sleeps, [1000]);
    });
});
