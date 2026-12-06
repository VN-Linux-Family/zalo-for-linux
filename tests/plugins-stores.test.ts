// @ts-nocheck
'use strict';

const { describe, it, after } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const os = require('os');
const advancedStore = require(path.join(__dirname, '..', 'plugins', 'advanced-settings', 'store'));
const offlineStore = require(path.join(__dirname, '..', 'plugins', 'offline', 'store'));
const userscripts = require(path.join(__dirname, '..', 'plugins', 'userscripts'));

describe('Plugin Stores & Persistence', () => {
    const tmpDir = path.join(os.tmpdir(), `zalo-test-${Date.now()}`);

    after(() => {
        try {
            fs.rmSync(tmpDir, { recursive: true, force: true });
        } catch (_) {}
    });

    describe('Offline Session Store', () => {
        it('creates session key from cookies', () => {
            const dummyCookies = [
                {
                    name: 'zpw_sek',
                    value: 'secret-val-1',
                    domain: 'zalo.me',
                    httpOnly: true,
                    secure: true,
                },
                {
                    name: 'other_cookie',
                    value: 'ignore',
                    domain: 'zalo.me',
                    httpOnly: false,
                    secure: false,
                },
            ];
            const key = offlineStore.sessionKey(dummyCookies);
            assert.ok(key !== null);
            assert.strictEqual(key.length, 32); // SHA-256 digest
        });

        it('encrypts, writes, and reads back offline session record', () => {
            const store = offlineStore.createStore(tmpDir);
            const key = Buffer.alloc(32, 0x07);

            const record = {
                version: 1,
                clientId: 'client-test-id-123',
                info: {
                    config: {
                        uid: '12345678',
                        settings: { features: { enableVoice: true } },
                    },
                    UIN: '12345678',
                    decryptKey: 'dummy-decrypt-key',
                },
            };

            assert.strictEqual(offlineStore.validRecord(record), true);

            const writeOk = store.write(key, record);
            assert.strictEqual(writeOk, true);

            const readBack = store.read(key);
            assert.ok(readBack !== null);
            assert.strictEqual(readBack.clientId, record.clientId);
            assert.strictEqual(readBack.info.UIN, record.info.UIN);

            // Wrong key fails decryption
            const wrongKey = Buffer.alloc(32, 0x99);
            assert.strictEqual(store.read(wrongKey), null);

            store.clear();
            assert.strictEqual(store.read(key), null);
        });
    });

    describe('Advanced Settings Store', () => {
        it('preserves settings owned by other plugins when writing advanced settings', () => {
            const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-settings-shared-'));
            try {
                fs.writeFileSync(
                    path.join(dir, 'zalo-linux-settings.json'),
                    JSON.stringify({
                        devMode: 1,
                        externalPluginSetting: 'keep-me',
                    }),
                );
                const store = advancedStore.createStore(dir);
                store.saveScreenshotDelay('withZalo', 250);
                const saved = JSON.parse(
                    fs.readFileSync(path.join(dir, 'zalo-linux-settings.json'), 'utf8'),
                );
                assert.equal(saved.devMode, 1);
                assert.equal(saved.externalPluginSetting, 'keep-me');
                assert.equal(saved.screenshotDelayWithZalo, 250);
            } finally {
                fs.rmSync(dir, { recursive: true, force: true });
            }
        });

        it('reads and initializes settings with empty values and default screenshot delays', () => {
            const store = advancedStore.createStore(path.join(tmpDir, 'adv'));
            const settings = store.read();
            assert.ok(settings !== undefined);
            assert.strictEqual(typeof settings.ringtone, 'string');
            assert.strictEqual(typeof settings.ringback, 'string');
            assert.strictEqual(settings.screenshotDelayWithZalo, 100);
            assert.strictEqual(settings.screenshotDelayWithoutZalo, 500);
        });
        it('uses stable error codes for validation failures', () => {
            const store = advancedStore.createStore(path.join(tmpDir, 'adv-codes'));
            assert.throws(
                () => store.save('invalid_kind', '/dummy/path.mp3'),
                (error) =>
                    error.code === advancedStore.ERROR_CODES.INVALID_SOUND_KIND &&
                    error.message === error.code,
            );
            assert.throws(
                () => store.saveScreenshotDelay('unknownKind', 100),
                (error) => error.code === advancedStore.ERROR_CODES.INVALID_SCREENSHOT_KIND,
            );
            assert.throws(
                () => store.saveScreenshotDelay('withZalo', 'not_a_number'),
                (error) => error.code === advancedStore.ERROR_CODES.INVALID_DELAY,
            );
            assert.throws(
                () => store.saveScreenshotDelay('withZalo', -1),
                (error) => error.code === advancedStore.ERROR_CODES.NEGATIVE_DELAY,
            );
            assert.throws(
                () => store.saveScreenshotDelay('withZalo', 10001),
                (error) => error.code === advancedStore.ERROR_CODES.MAX_DELAY_EXCEEDED,
            );
            assert.throws(
                () => store.validatePath('relative.mp3'),
                (error) => error.code === advancedStore.ERROR_CODES.ABSOLUTE_PATH_REQUIRED,
            );
            assert.throws(
                () => store.validatePath('/tmp/file.exe'),
                (error) => error.code === advancedStore.ERROR_CODES.UNSUPPORTED_AUDIO_FORMAT,
            );
            assert.throws(
                () => store.validatePath('/no/such/file.mp3'),
                (error) => error.code === advancedStore.ERROR_CODES.AUDIO_FILE_UNREADABLE,
            );
        });

        it('validates sound kinds properly', () => {
            const store = advancedStore.createStore(path.join(tmpDir, 'adv'));
            assert.throws(() => store.save('invalid_kind', '/dummy/path.mp3'));
        });

        it('saves and reads custom screenshot delays for withZalo and withoutZalo', () => {
            const advDir = path.join(tmpDir, 'adv-delay');
            const store = advancedStore.createStore(advDir);

            const savedWith = store.saveScreenshotDelay('withZalo', 250);
            assert.strictEqual(savedWith.screenshotDelayWithZalo, 250);

            const savedWithout = store.saveScreenshotDelay('withoutZalo', 750);
            assert.strictEqual(savedWithout.screenshotDelayWithoutZalo, 750);

            const readBack = store.read();
            assert.strictEqual(readBack.screenshotDelayWithZalo, 250);
            assert.strictEqual(readBack.screenshotDelayWithoutZalo, 750);
        });

        it('validates screenshot delay input values and kinds', () => {
            const store = advancedStore.createStore(path.join(tmpDir, 'adv-val'));
            assert.throws(() => store.saveScreenshotDelay('unknownKind', 100));
            assert.throws(() => store.saveScreenshotDelay('withZalo', -50));
            assert.throws(() => store.saveScreenshotDelay('withoutZalo', 15000));
            assert.throws(() => store.saveScreenshotDelay('withZalo', 'not_a_number'));

            // Empty string resets to default
            const resetWith = store.saveScreenshotDelay('withZalo', '');
            assert.strictEqual(resetWith.screenshotDelayWithZalo, 100);
            const resetWithout = store.saveScreenshotDelay('withoutZalo', '');
            assert.strictEqual(resetWithout.screenshotDelayWithoutZalo, 500);
        });
    });

    describe('Userscripts validation errors', () => {
        it('uses stable error codes for invalid scripts', () => {
            assert.throws(
                () => userscripts.normalizeScript({ code: '' }),
                (error) =>
                    error.code === userscripts.ERROR_CODES.EMPTY_SCRIPT &&
                    error.message === error.code,
            );
            assert.throws(
                () => userscripts.normalizeScript({ code: 'x'.repeat(2 * 1024 * 1024 + 1) }),
                (error) => error.code === userscripts.ERROR_CODES.SCRIPT_TOO_LARGE,
            );
            assert.throws(
                () =>
                    userscripts.normalizeScript({ code: 'console.log(1)', name: 'x'.repeat(161) }),
                (error) => error.code === userscripts.ERROR_CODES.NAME_TOO_LONG,
            );
        });

        it('maps web @match rules to the desktop Zalo renderer and honors include/exclude rules', () => {
            const desktopUrl = 'file:///mnt/app/pc-dist/index.html';
            const script = (metadata) => ({
                code: '// ==UserScript==\n' + metadata + '\n// ==/UserScript==',
            });
            assert.equal(
                userscripts.scriptMatches(script('// @match https://chat.zalo.me/*'), desktopUrl),
                true,
                'a standard Tampermonkey Zalo web match also applies to the desktop file renderer',
            );
            assert.equal(
                userscripts.scriptMatches(script('// @match https://*.zalo.me/*'), desktopUrl),
                true,
                'wildcard Zalo host matches are evaluated against the desktop alias',
            );
            assert.equal(
                userscripts.scriptMatches(
                    script('// @include /^file:\\/\\/\\/mnt\\/app/'),
                    desktopUrl,
                ),
                true,
                'regular-expression @include rules can target the actual desktop URL',
            );
            assert.equal(
                userscripts.scriptMatches(
                    script(
                        '// @match https://chat.zalo.me/*\n// @exclude-match https://chat.zalo.me/',
                    ),
                    desktopUrl,
                ),
                false,
                'an explicit exclude rule wins over a matching include rule',
            );
            assert.equal(
                userscripts.scriptMatches(script('// @exclude-match <all_urls>'), desktopUrl),
                false,
                'exclude rules also apply when a script has no positive match metadata',
            );
            assert.equal(
                userscripts.scriptMatches({ code: 'console.log("default match")' }, desktopUrl),
                true,
                'scripts without match metadata retain the documented all-pages default',
            );
        });

        it('builds isolated per-script GM storage helpers and metadata', () => {
            const values = new Map();
            const styles = [];
            const localStorage = {
                getItem: (key) => (values.has(key) ? values.get(key) : null),
                setItem(key, value) {
                    values.set(key, value);
                    Object.defineProperty(this, key, {
                        value,
                        enumerable: true,
                        configurable: true,
                    });
                },
                removeItem(key) {
                    values.delete(key);
                    delete this[key];
                },
            };
            const document = {
                head: { appendChild: (style) => styles.push(style) },
                createElement: () => ({}),
            };
            const window = { localStorage };
            const source = userscripts.buildExecution({
                id: 'script-a',
                name: 'Safe Script',
                version: '2.0',
                description: 'Fixture',
                code: "GM_setValue('count', 3); window.__result = {value: GM_getValue('count'), keys: GM_listValues(), info: GM_info.script, unsafe: unsafeWindow === window}; GM_addStyle('.test { display: none }');",
            });
            const vm = require('node:vm');
            vm.runInNewContext(source, { window, localStorage, document, console });
            assert.deepEqual(JSON.parse(JSON.stringify(window.__result)), {
                value: 3,
                keys: ['count'],
                info: { name: 'Safe Script', version: '2.0', description: 'Fixture' },
                unsafe: true,
            });
            assert.ok(
                values.has('zalux-userscript:script-a:count'),
                'GM values are namespaced to the owning script id',
            );
            assert.equal(styles.length, 1);
            assert.equal(styles[0].textContent, '.test { display: none }');
            assert.match(source, /sourceURL=userscript:\/\/Safe-Script\.user\.js/);
        });
    });
});
