'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const {
    patchContent,
    patchInitSizeFallback,
    collectEdits,
    isAlreadyPatched,
    MIN_WINDOW_HEIGHT,
    MIN_LOGIN_HEIGHT,
    ORIGINAL_INIT_SIZE_FALLBACK,
    PATCHED_INIT_SIZE_FALLBACK,
} = require('../scripts/patches/patch-window-min-height');

const SAMPLE_SIZE_CONSTANTS =
    'const x={ENABLE_KEEP_WINDOW_SCREEN:w,SizeConstants:{DEFAULT_WIDTH:1e3,DEFAULT_HEIGHT:720,DEFAULT_CHILD_WIDTH:600,DEFAULT_CHILD_HEIGHT:680,DEFAULT_LOGIN_WIDTH:420,DEFAULT_LOGIN_HEIGHT:644,MIN_LOGIN_WIDTH:420,MIN_LOGIN_HEIGHT:620,DEFAULT_MIN_WIDTH:550,DEFAULT_MIN_HEIGHT:680,REGISTER_WIN_W:420,REGISTER_WIN_H:620},initSizeConfig:function(e,t){' +
    ORIGINAL_INIT_SIZE_FALLBACK +
    '}};';

describe('patch-window-min-height', () => {
    it('lowers main and login minimum heights while preserving widths and defaults', () => {
        const result = patchContent(SAMPLE_SIZE_CONSTANTS);
        assert.equal(result.status, 'patched');
        assert.ok(result.content.includes(`DEFAULT_MIN_HEIGHT:${MIN_WINDOW_HEIGHT}`));
        assert.ok(result.content.includes(`MIN_LOGIN_HEIGHT:${MIN_LOGIN_HEIGHT}`));
        assert.ok(result.content.includes('DEFAULT_MIN_WIDTH:550'));
        assert.ok(result.content.includes('MIN_LOGIN_WIDTH:420'));
        assert.ok(result.content.includes('DEFAULT_WIDTH:1e3'));
        assert.ok(result.content.includes('DEFAULT_HEIGHT:720'));
        assert.ok(result.content.includes('DEFAULT_LOGIN_HEIGHT:644'));
        assert.ok(result.content.includes(PATCHED_INIT_SIZE_FALLBACK));
        assert.ok(!result.content.includes(ORIGINAL_INIT_SIZE_FALLBACK));
        assert.equal(isAlreadyPatched(result.content), true);
    });

    it('is idempotent on already-patched content', () => {
        const first = patchContent(SAMPLE_SIZE_CONSTANTS);
        const second = patchContent(first.content);
        assert.equal(second.status, 'already');
        assert.equal(second.content, first.content);
        assert.equal(collectEdits(first.content).edits.length, 0);
        assert.equal(patchInitSizeFallback(first.content), first.content);
    });

    it('clamps non-win32 initSizeConfig fallback to workArea dimensions', () => {
        const fn = new Function(
            'e',
            't',
            'a',
            's',
            `${PATCHED_INIT_SIZE_FALLBACK}; return { a, s };`,
        );

        // 1920x1080 @ 150% scaling -> logical 1280x720, workArea 1280x672 (48px panel)
        const scaled = fn(
            { workArea: { width: 1280, height: 672 } },
            { width: 1000, height: 720 },
            1000,
            720,
        );
        assert.deepEqual(scaled, { a: 1000, s: 672 });

        // 1600x900 @ 150% scaling -> logical 1066x600, workArea 1066x552
        const small = fn(
            { workArea: { width: 1066, height: 552 } },
            { width: 1000, height: 720 },
            1200,
            800,
        );
        assert.deepEqual(small, { a: 1000, s: 552 });

        // Fits within workArea -> keeps saved dimensions
        const fits = fn(
            { workArea: { width: 1920, height: 1040 } },
            { width: 1000, height: 720 },
            900,
            600,
        );
        assert.deepEqual(fits, { a: 900, s: 600 });

        // Missing workArea -> falls back to defaults
        const noArea = fn({}, { width: 1000, height: 720 }, 900, 600);
        assert.deepEqual(noArea, { a: 1000, s: 720 });
    });

    it('throws when SizeConstants is missing', () => {
        assert.throws(() => patchContent('const other={a:1};'), /SizeConstants object not found/);
    });
});
