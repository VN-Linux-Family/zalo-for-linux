// @ts-nocheck
'use strict';

(function testGroup_plugin_language_integration_test_js() {
    const { describe, it } = require('node:test');
    const assert = require('node:assert/strict');
    const fs = require('node:fs');
    const path = require('node:path');

    const root = require('../scripts/utils/paths').ROOT;
    const read = (file) => fs.readFileSync(path.join(root, file), 'utf8');

    describe('Language Core integration for plugin-owned dictionaries', () => {
        it('keeps Language Core as locale source and request broadcaster only', () => {
            const core = read('plugins/language-core/renderer.ts');
            assert.match(core, /function registerPlugin\(options\)/);
            assert.match(core, /LANGUAGE_UPDATE_REQUEST/);
            assert.doesNotMatch(core, /function translate\(/);
            assert.doesNotMatch(core, /validateMessages/);
            assert.doesNotMatch(core, /messages: options/);
            assert.match(core, /registerPlugin: registerPlugin/);
        });

        it('keeps Advanced Settings native and connects its Zalo menu to Language Core', () => {
            const main = read('plugins/advanced-settings/index.ts');
            const orchestrator = read('plugins/index.ts');
            const menu = read('plugins/advanced-settings/inject-menu.ts');
            const dictionary = JSON.parse(read('plugins/advanced-settings/locale.json'));
            assert.equal(dictionary.plugin, 'advanced-settings');
            assert.equal(dictionary.messages['advanced-settings.menu.open'].vi, 'Cài đặt nâng cao');
            assert.equal(
                dictionary.messages['advanced-settings.menu.open'].en,
                'Advanced Settings',
            );
            assert.equal(
                dictionary.messages['advanced-settings.withZalo'].en,
                'Screenshot with Zalo window',
            );
            assert.equal(
                dictionary.messages['advanced-settings.withoutZalo'].en,
                'Screenshot WITHOUT Zalo window',
            );
            assert.equal(
                dictionary.messages['advanced-settings.withZalo'].vi,
                'Chụp kèm với cửa sổ Zalo',
            );
            assert.equal(
                dictionary.messages['advanced-settings.withoutZalo'].vi,
                'Chụp KHÔNG kèm cửa sổ Zalo',
            );
            assert.match(menu, /registry\.registerSlot\('settings-menu'/);
            assert.match(menu, /render: \(React\) => React\.createElement/);
            assert.match(menu, /function AdvancedSettingsPanel/);
            assert.match(menu, /React\.useEffect/);
            assert.match(menu, /function registerNativeComponents\(\)/);
            assert.match(menu, /source\.includes\('textKey'\)/);
            assert.match(menu, /onChange: async \(next\) =>/);
            assert.match(
                menu,
                /scheduleSave\(\s*kind,\s*\(nextValue\) => saveSound\(kind, nextValue\),\s*value,?\s*\)/,
            );
            assert.match(menu, /scheduleSave\(\s*statusKey,/);
            assert.match(menu, /await flushSave\(kind\)/);
            assert.match(
                menu,
                /const flushSave = \(key\) => \{[\s\S]*?return runScheduledSave\(key, scheduled\);[\s\S]*?return savePromises\.current\[key\]/,
            );
            assert.match(menu, /saveVersions\.current/);
            assert.match(menu, /scheduledSaves\.current/);
            assert.match(menu, /LINUX_ADVANCED_SETTINGS_RPC:/);
            assert.doesNotMatch(menu, /openManager/);
            assert.equal(
                dictionary.messages['advanced-settings.openManager'],
                undefined,
                'the launcher does not retain a redundant Open translation',
            );
            assert.match(main, /mainWindow = win/);
            assert.match(
                orchestrator,
                /advancedSettingsPlugin\.register\(\{[\s\S]*?appDir,/,
                'Advanced Settings receives the resolved external Zalo app directory',
            );
            assert.match(main, /dispatchRpc\(request\.method, request\.args\)/);
            assert.match(main, /\.\.\.require\('\.\.\/userscripts\/locale\.json'\)\.messages/);
            assert.match(menu, /function connectLanguageCore\(\)/);
            assert.match(menu, /registry\.updateSlot\('settings-menu', 'advanced-settings'/);
            assert.doesNotMatch(menu, /panel\.innerHTML|function actionButton|function toggleRow/);
            assert.doesNotMatch(menu, /zalo-language:changed|__ZALO_LANGUAGE_BRIDGE__/);
            assert.doesNotMatch(
                menu,
                /native\.Settings|Settings\.SectionContent|Settings\.TextWrap/,
            );
            assert.doesNotMatch(menu, /<input|<button/);
            assert.equal(
                fs.existsSync(path.join(root, 'plugins/advanced-settings/index.html')),
                false,
            );
            assert.equal(
                fs.existsSync(path.join(root, 'plugins/advanced-settings/settings.js')),
                false,
            );
            assert.equal(
                fs.existsSync(path.join(root, 'plugins/advanced-settings/settings.css')),
                false,
                'Advanced Settings reuses the stylesheet already loaded by Zalo instead of shipping local CSS',
            );
            assert.doesNotMatch(
                main,
                /settings\.css|menuStyles|menuStyleScript/,
                'the plugin never injects a CSS override or resolves a randomized CSS asset name',
            );
            assert.match(
                menu,
                /create\(\s*StackPage,\s*\{\s*pageId,\s*noFirstInAnimation: pageId === 'advanced-settings',\s*unmountOnExit: !keepMounted,?\s*\}/,
            );
            assert.match(menu, /className: 'setting--bottom'/);
            assert.match(
                menu,
                /Header\s*\?\s*create\(Header, \{\s*titleTextKey: title,\s*noSticky: true,\s*onBack:\s*pageId === 'advanced-settings'\s*\?\s*undefined\s*:\s*\(\) => navigationRef\.current\.back\(\),?/,
                'each native child-page Header supplies the StackNavigation back action and native non-sticky page-header contract',
            );
            assert.doesNotMatch(
                menu,
                /advanced-settings-panel|advanced-settings-scrollbar|advanced-settings-content/,
            );
            assert.match(menu, /justifyContent: 'flex-end',\s*width: 280/);
        });

        it('embeds the Userscripts Manager in the native Settings stack with its own locale dictionary', () => {
            const menu = read('plugins/advanced-settings/inject-menu.ts');
            const advanced = read('plugins/advanced-settings/index.ts');
            const userscriptsMain = read('plugins/userscripts/index.ts');
            const orchestrator = read('plugins/index.ts');
            const userscripts = JSON.parse(read('plugins/userscripts/locale.json'));
            assert.equal(userscripts.plugin, 'userscripts');
            assert.match(advanced, /\.\.\.require\('\.\.\/userscripts\/locale\.json'\)\.messages/);
            assert.match(menu, /const UserscriptsManager = \(\{ onScriptsChange \}\) =>/);
            assert.match(menu, /userscripts-manager/);
            assert.match(menu, /create\(Input,/);
            assert.match(
                menu,
                /create\(\s*Input,\s*\{\s*tagName: 'textarea',\s*'data-id': 'userscripts-source-editor'/,
            );
            assert.match(menu, /create\(Toggle,/);
            assert.match(
                menu,
                /editorPages\.map\(\(page\) => create\(editorType\.current, \{ key: page\.pageId, page \}\)\)/,
            );
            assert.match(
                menu,
                /name\.trim\(\) \|\| translateUserscripts\('managerScriptNamePlaceholder'\)/,
                'each native editor subpage uses its current name or the current-locale Input placeholder as its navigation title',
            );
            assert.match(
                menu,
                /action\(\s*translateUserscripts\('delete'\),\s*remove,\s*'medium',\s*editorBusy,\s*false,\s*'danger',?\s*\)/,
            );
            assert.match(
                menu,
                /action\(\s*translateUserscripts\('saveCode'\),\s*save,\s*'medium',\s*editorBusy,\s*false,\s*'primary',?\s*\)/,
            );
            for (const method of ['list', 'save', 'remove', 'toggle', 'import-file']) {
                assert.ok(
                    menu.includes("rpc('userscripts:" + method + "'"),
                    'manager exposes ' + method,
                );
            }
            assert.match(advanced, /setUserscriptsHandler/);
            assert.match(userscriptsMain, /advancedSettings\.getLocale\(\)/);
            assert.match(
                orchestrator,
                /userscriptsPlugin\.register\(\{ app, ipcMain, advancedSettings, dialog, appDir \}\)/,
                'Userscripts receives the same resolved Zalo app directory as Advanced Settings',
            );
            assert.doesNotMatch(
                advanced,
                /new BrowserWindow\(/,
                'the Userscripts page does not create its own window',
            );
            assert.doesNotMatch(menu, /manager\.css|userscripts-manager\.css/);
            assert.match(userscriptsMain, /advancedSettings\.getLocale\(\)/);
            for (const key of Object.keys(userscripts.messages)) {
                assert.ok(key.startsWith('userscripts.'));
                assert.deepEqual(Object.keys(userscripts.messages[key]).sort(), ['en', 'vi']);
            }
        });

        it('keeps Dev Mode on its own dictionary and fans Language Core updates to it', () => {
            const orchestrator = read('plugins/index.ts');
            const main = read('main.ts');
            const devMode = read('plugins/dev-mode/index.ts');
            const dictionary = JSON.parse(read('plugins/dev-mode/locale.json'));
            assert.equal(dictionary.plugin, 'dev-mode');
            assert.equal(dictionary.messages['dev-mode.toggleDevTools'].vi, 'Bật/tắt DevTools');
            assert.equal(dictionary.messages['dev-mode.toggleDevTools'].en, 'Toggle DevTools');
            assert.match(devMode, /onLanguageUpdateRequest\(request\)/);
            assert.match(devMode, /translate\('toggleDevTools'\)/);
            assert.match(orchestrator, /activeDevMode = devMode/);
            assert.match(orchestrator, /\['dev-mode', activeDevMode\]/);
            assert.match(
                main,
                /plugins\.updateLanguage\(locale\)[\s\S]{0,100}updateTrayVisibilityMenu\(\)/,
            );
        });

        it('relays locale updates to both ZCall windows without re-rendering the call UI', () => {
            const main = read('main.ts');
            const zcall = read('plugins/zcall/index.ts');
            const window = read('plugins/zcall/window.ts');
            const incoming = read('plugins/zcall/incoming.ts');
            const callUi = read('plugins/zcall/ui/call.ts');
            const incomingUi = read('plugins/zcall/ui/incoming.ts');
            const callHtml = read('plugins/zcall/ui/call.html');
            const incomingHtml = read('plugins/zcall/ui/incoming.html');
            const dictionary = JSON.parse(read('plugins/zcall/ui/locale.json'));
            assert.equal(dictionary.plugin, 'zcall');
            assert.ok(dictionary.messages['zcall.mute']);
            assert.match(main, /zcall\.onLanguageUpdateRequest/);
            assert.match(zcall, /onLanguageUpdateRequest/);
            assert.match(window, /zcall-ui-language/);
            assert.match(incoming, /zcall-ui-language/);
            assert.match(callUi, /window\.zcallI18n\.apply\(locale\)/);
            assert.match(callUi, /function render\(\)/);
            assert.match(
                callUi,
                /const tr = \(key, params\) => window\.zcallI18n\.t\(key, params\)/,
            );
            assert.doesNotMatch(
                callUi,
                /updateLocaleLabels|localizedStatus|localeState|data-locale-key/,
            );
            assert.doesNotMatch(callUi, /zcall-ui-language.{0,160}render\(\)/s);
            assert.match(incomingUi, /window\.zcallI18n\.apply\(locale\)/);
            assert.match(incomingUi, /function updateIncomingSubtitle\(s\)/);
            assert.match(incomingUi, /currentIncomingState = s/);
            assert.doesNotMatch(incomingUi, /updateIncomingLocaleLabels|renderIncoming/);
            assert.doesNotMatch(incomingUi, /zcall-ui-language.{0,160}renderIncoming\(/s);
            assert.match(callHtml, /i18n\.js/);
            assert.match(incomingHtml, /i18n\.js/);
            for (const source of [callUi, incomingUi]) {
                for (const match of source.matchAll(/tr\('([^']+)'\)/g)) {
                    assert.ok(
                        dictionary.messages['zcall.' + match[1]],
                        'missing ZCall key: ' + match[1],
                    );
                }
            }
            for (const html of [callHtml, incomingHtml]) {
                for (const match of html.matchAll(/data-i18n-key="([^"]+)"/g)) {
                    assert.ok(
                        dictionary.messages['zcall.' + match[1]],
                        'missing ZCall HTML key: ' + match[1],
                    );
                }
            }
        });

        it('relays plugin-owned Screenshot dictionary without requiring JSON in sandboxed preload', () => {
            const main = read('plugins/index.ts');
            const plugin = read('plugins/screenshot/index.ts');
            const preload = read('plugins/screenshot/ui/preload.ts');
            const renderer = read('plugins/screenshot/ui/screencap.ts');
            const html = read('plugins/screenshot/ui/index.html');
            const dictionary = JSON.parse(read('plugins/screenshot/ui/locale.json'));
            assert.equal(dictionary.plugin, 'screenshot');
            assert.ok(dictionary.messages['screenshot.hint']);
            assert.match(main, /activeScreenshot = screenshotPlugin\.register/);
            assert.match(plugin, /onLanguageUpdateRequest\(request\)/);
            assert.match(plugin, /screencap:language/);
            assert.doesNotMatch(preload, /require\(['"]\.\/locale\.json['"]\)/);
            assert.match(plugin, /screenshotLocaleMessages/);
            assert.match(plugin, /messages: screenshotLocaleMessages/);
            assert.match(preload, /onLanguageUpdate/);
            assert.match(renderer, /screenshotMessages/);
            assert.match(renderer, /onLanguageUpdate\(applyScreenshotLocale\)/);
            assert.match(html, /data-i18n-key="hint"/);
            assert.match(renderer, /const baseCanvas = document\.getElementById\('base-canvas'\)/);
        });

        it('keeps eight independent, schema-compatible locale JSON dictionaries', () => {
            for (const [file, plugin] of [
                ['plugins/tray-menu/locale.json', 'tray-menu'],
                ['plugins/dev-mode/locale.json', 'dev-mode'],
                ['plugins/advanced-settings/locale.json', 'advanced-settings'],
                ['plugins/userscripts/locale.json', 'userscripts'],
                ['plugins/zcall/ui/locale.json', 'zcall'],
                ['plugins/screenshot/ui/locale.json', 'screenshot'],
                ['plugins/recalled-messages/locale.json', 'recalled-messages'],
                ['plugins/offline/locale.json', 'offline'],
            ]) {
                const dictionary = JSON.parse(read(file));
                assert.equal(dictionary.schemaVersion, 1);
                assert.equal(dictionary.plugin, plugin);
                assert.ok(Object.keys(dictionary.messages).length > 0);
                for (const [key, pair] of Object.entries(dictionary.messages)) {
                    assert.ok(key.startsWith(plugin + '.'));
                    assert.deepEqual(Object.keys(pair).sort(), ['en', 'vi']);
                    assert.equal(typeof pair.vi, 'string');
                    assert.equal(typeof pair.en, 'string');
                }
            }
        });
    });
})();

(function testGroup_tray_menu_language_test_js() {
    const { describe, it } = require('node:test');
    const assert = require('node:assert/strict');
    const { buildTrayMenuTemplate } = require('../plugins/tray-menu');

    describe('Tray Menu language integration', () => {
        const onToggleVisibility = () => 'toggle';
        const onQuit = () => 'quit';

        it('translates only tray-owned labels for Vietnamese and English', () => {
            const vi = buildTrayMenuTemplate({
                locale: 'vi',
                visible: true,
                onToggleVisibility,
                onQuit,
            });
            const en = buildTrayMenuTemplate({
                locale: 'en',
                visible: false,
                onToggleVisibility,
                onQuit,
            });
            assert.deepEqual(
                vi.map((item) => item.label),
                ['Ẩn Zalo', 'Thoát'],
            );
            assert.deepEqual(
                en.map((item) => item.label),
                ['Open Zalo', 'Quit'],
            );
        });

        it('preserves the original Vietnamese labels until Zalo publishes a locale', () => {
            const menu = buildTrayMenuTemplate({
                locale: null,
                visible: false,
                onToggleVisibility,
                onQuit,
            });
            assert.deepEqual(
                menu.map((item) => item.label),
                ['Mở Zalo', 'Thoát'],
            );
        });

        it('passes Dev Mode menu items through unchanged and in the same position', () => {
            const devModeItem = {
                label: 'Toggle DevTools',
                click: () => 'devtools',
                type: 'normal',
            };
            const menu = buildTrayMenuTemplate({
                locale: 'en',
                visible: true,
                devModeItems: [devModeItem],
                onToggleVisibility,
                onQuit,
            });
            assert.strictEqual(menu[1], devModeItem);
            assert.equal(menu[1].label, 'Toggle DevTools');
            assert.strictEqual(menu[1].click, devModeItem.click);
            assert.deepEqual(
                menu.map((item) => item.label),
                ['Hide Zalo', 'Toggle DevTools', 'Quit'],
            );
        });

        it('preserves visibility and quit callbacks', () => {
            const menu = buildTrayMenuTemplate({
                locale: 'vi',
                visible: false,
                onToggleVisibility,
                onQuit,
            });
            assert.strictEqual(menu[0].click, onToggleVisibility);
            assert.strictEqual(menu[1].click, onQuit);
        });

        it('does not add Dev Mode item when Dev Mode supplies none', () => {
            const menu = buildTrayMenuTemplate({
                locale: 'en',
                visible: true,
                devModeItems: [],
                onToggleVisibility,
                onQuit,
            });
            assert.deepEqual(
                menu.map((item) => item.label),
                ['Hide Zalo', 'Quit'],
            );
        });
    });
})();

(function testGroup_zcall_ui_i18n_test_js() {
    const { describe, it } = require('node:test');
    const assert = require('node:assert/strict');
    const fs = require('node:fs');
    const path = require('node:path');
    const vm = require('node:vm');

    const uiDir = path.join(__dirname, '..', 'plugins', 'zcall', 'ui');
    const source = fs.readFileSync(path.join(uiDir, 'i18n.js'), 'utf8');

    function loadUiI18n(page) {
        const html = { lang: '' };
        const window = { location: { href: new URL(page, 'file://' + uiDir + '/').href } };
        vm.runInNewContext(source, {
            window,
            URL,
            require,
            document: { documentElement: html },
        });
        return { api: window.zcallI18n, html };
    }

    describe('ZCall renderer translations', () => {
        it('loads the plugin dictionary beside the call page, independent of process cwd', () => {
            const { api, html } = loadUiI18n('call.html');
            assert.equal(api.getLocale(), 'vi');
            assert.equal(api.t('end'), 'Kết thúc');
            assert.equal(api.apply('en'), true);
            assert.equal(api.getLocale(), 'en');
            assert.equal(api.t('end'), 'End call');
            assert.equal(html.lang, 'en');
        });

        it('loads the same plugin dictionary beside the incoming-call page', () => {
            const { api } = loadUiI18n('incoming.html');
            assert.equal(api.t('answer'), 'Trả lời');
            assert.equal(api.apply('en'), true);
            assert.equal(api.t('answer'), 'Answer');
        });

        it('keeps invalid locale updates from changing the active dictionary', () => {
            const { api } = loadUiI18n('call.html');
            assert.equal(api.apply('fr'), false);
            assert.equal(api.getLocale(), 'vi');
            assert.equal(api.t('end'), 'Kết thúc');
        });
    });
})();
