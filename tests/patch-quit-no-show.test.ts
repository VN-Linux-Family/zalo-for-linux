'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const { parseAst, applyEdits } = require('../scripts/utils/ast-transform');
const patch = require('../scripts/patches/patch-quit-no-show');

describe('patch-quit-no-show', () => {
    it('preserves the existing AST-plus-fallback output and becomes idempotent', () => {
        const source = 'function f(){return x || this.mainWindow.show();}';
        const root = parseAst(source);
        const astResult = patch.collectEdits(source, root);
        assert.equal(astResult.edits.length, 1);
        const afterAst = applyEdits(root, astResult.edits);
        assert.equal(patch.isAlreadyPatched(afterAst), false);

        const afterFallback = patch.patchQuitContent(afterAst);
        assert.equal(afterFallback.split(patch.AST_PATCHED).length - 1, 2);
        assert.equal(patch.isAlreadyPatched(afterFallback), true);
        assert.equal(patch.patchQuitContent(afterFallback), afterFallback);
    });
});
