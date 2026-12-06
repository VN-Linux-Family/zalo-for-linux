'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {
    findJavaScriptFiles,
    isGroupOwnedPcBundle,
} = require('../scripts/patches/patch-xdg-user-dirs');

describe('patch-xdg-user-dirs group-owned bundle discovery', () => {
    it('excludes only bundles already transformed by the compact, lazy, main-startup, search and sync groups', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-xdg-group-owned-'));
        const lazy = path.join(root, 'lazy');
        fs.mkdirSync(lazy);
        const names = [
            'compact-app-pc.hash.js',
            'search-worker.hash.js',
            'sync-v2-sub-worker.hash.js',
            'other-worker.hash.js',
        ];
        for (const name of names) fs.writeFileSync(path.join(root, name), '');
        for (const name of [
            'default-login-main-startup-shared-worker.hash.js',
            'main-startup.hash.js',
            'default-login-main-startup-shared-worker-znotification.hash.js',
            'login-startup.hash.js',
            'other.hash.js',
        ])
            fs.writeFileSync(path.join(lazy, name), '');

        try {
            const all = findJavaScriptFiles(root, { pcDistDir: root })
                .map((file) => path.relative(root, file))
                .sort();
            const remaining = findJavaScriptFiles(root, {
                excludeGroupedPcBundles: true,
                pcDistDir: root,
            })
                .map((file) => path.relative(root, file))
                .sort();

            assert.equal(all.length, 9);
            assert.deepEqual(remaining, [
                'lazy/default-login-main-startup-shared-worker-znotification.hash.js',
                'lazy/login-startup.hash.js',
                'lazy/other.hash.js',
                'other-worker.hash.js',
            ]);
            assert.equal(
                isGroupOwnedPcBundle(path.join(root, 'compact-app-pc.hash.js'), root),
                true,
            );
            assert.equal(
                isGroupOwnedPcBundle(
                    path.join(lazy, 'default-login-main-startup-shared-worker.hash.js'),
                    root,
                ),
                true,
            );
            assert.equal(isGroupOwnedPcBundle(path.join(lazy, 'main-startup.hash.js'), root), true);
            assert.equal(
                isGroupOwnedPcBundle(
                    path.join(
                        lazy,
                        'default-login-main-startup-shared-worker-znotification.hash.js',
                    ),
                    root,
                ),
                false,
            );
            assert.equal(
                isGroupOwnedPcBundle(path.join(lazy, 'login-startup.hash.js'), root),
                false,
            );
        } finally {
            fs.rmSync(root, { recursive: true, force: true });
        }
    });

    it('excludes main.js, preload-render.js and compact-app.js after their existing group passes', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-xdg-main-owned-'));
        for (const name of ['main.js', 'preload-render.js', 'compact-app.js', 'other.js']) {
            fs.writeFileSync(path.join(root, name), '');
        }
        try {
            const remaining = findJavaScriptFiles(root, {
                excludeGroupedMainDistBundles: true,
                excludeGroupedCompactApp: true,
                mainDistDir: root,
            })
                .map((file) => path.relative(root, file))
                .sort();
            assert.deepEqual(remaining, ['other.js']);
        } finally {
            fs.rmSync(root, { recursive: true, force: true });
        }
    });

    it('excludes compact-app-preload when XDG is batched before the Flatpak pass', () => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-xdg-flatpak-owned-'));
        for (const name of ['compact-app-preload.js', 'preload-noti.js']) {
            fs.writeFileSync(path.join(root, name), '');
        }
        try {
            const remaining = findJavaScriptFiles(root, {
                excludeFlatpakCompactAppPreload: true,
                mainDistDir: root,
            })
                .map((file) => path.relative(root, file))
                .sort();
            assert.deepEqual(remaining, ['preload-noti.js']);
        } finally {
            fs.rmSync(root, { recursive: true, force: true });
        }
    });
});
