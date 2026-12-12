'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const logger = require('../utils/logger');
const { APP_PC_DIST } = require('../utils/paths');
const { parseAst, applyEdits, extractEnclosingBlock } = require('../utils/ast-transform');

type SgNode = import('../utils/ast-transform').SgNode;
type SgEdit = import('../utils/ast-transform').SgEdit;

interface WebpackRuntime {
    fn: SgNode;
    requireName: string;
    moduleId: string;
    moduleName: string;
    factoryName: string;
    cacheName: string;
    factoryCall: SgNode;
    depth: number;
}

interface SettingsAnchor {
    statement: SgNode;
    react: string;
    items: string | undefined;
}

interface Attachment {
    replace(value: string): SgEdit;
    text(): string;
}

interface SnippetBlock {
    start: number;
    end: number;
    snippet: string;
}

const MARKER = '/* plugin-component-registry */';
const SETTINGS_INJECT =
    'const [__pluginSettingsRevision,__setPluginSettingsRevision]=s.a.useState(0);s.a.useEffect(()=>{const __registry=window.ZaloPluginRegistry;if(!__registry||typeof __registry.subscribeSlot!=="function")return;const __unsubscribe=__registry.subscribeSlot("settings-menu",()=>__setPluginSettingsRevision(value=>value+1));if(__registry.getSlot("settings-menu").length)__setPluginSettingsRevision(value=>value+1);return __unsubscribe},[]);if(window.ZaloPluginRegistry){const __pluginSettingsItems=window.ZaloPluginRegistry.getSlot("settings-menu");for(const __pluginSettingsItem of __pluginSettingsItems){if(!te.some(__entry=>__entry.id===__pluginSettingsItem.id))te.push({id:__pluginSettingsItem.id,title:__pluginSettingsItem.title,icon:__pluginSettingsItem.icon,content:typeof __pluginSettingsItem.render==="function"?__pluginSettingsItem.render(s.a):__pluginSettingsItem.content})}};';
const INJECT = `${MARKER};if(typeof window!=="undefined"){window.__zaloPluginModuleHooks=window.__zaloPluginModuleHooks||[];window.ZaloPluginRegistry=window.ZaloPluginRegistry||(()=>{const hooks=window.__zaloPluginModuleHooks;const runtimes=new Set;const apply=(mod,id,req)=>{for(const hook of hooks){try{if(hook&&(!hook.match||hook.match(id,mod.exports,req))&&typeof hook.transform==="function")hook.transform(mod,id,req)}catch(error){console.error("[Zalo plugin module hook]",hook&&hook.id,error)}}};const slots=Object.create(null);const slotListeners=Object.create(null);const api={registerSlot(slot,item){if(typeof slot!=="string"||!slot||!item||typeof item.id!=="string"||!item.id)throw new TypeError("Slot registration requires slot and item id");const list=slots[slot]||(slots[slot]=[]);if(list.some(entry=>entry.id===item.id))return false;list.push(item);for(const listener of slotListeners[slot]||[]){try{listener(list.slice())}catch(error){console.error("[Zalo plugin slot listener]",slot,error)}}return true},getSlot(slot){return (slots[slot]||[]).slice()},updateSlot(slot,id,updates){const list=slots[slot]||[];const item=list.find(entry=>entry.id===id);if(!item)return false;Object.assign(item,updates);for(const listener of slotListeners[slot]||[]){try{listener(list.slice())}catch(error){console.error("[Zalo plugin slot listener]",slot,error)}}return true},subscribeSlot(slot,listener){if(typeof listener!=="function")throw new TypeError("Slot listener must be a function");const listeners=slotListeners[slot]||(slotListeners[slot]=new Set);listeners.add(listener);return()=>listeners.delete(listener)},registerModuleHook(hook){if(!hook||typeof hook.id!=="string"||!hook.id||typeof hook.transform!=="function")throw new TypeError("Module hook requires id and transform");if(hooks.some(item=>item.id===hook.id))return false;hooks.push(hook);for(const runtime of runtimes)if(runtime&&runtime.c&&typeof runtime.c==="object")for(const key of Object.keys(runtime.c)){const mod=runtime.c[key];if(mod)apply(mod,key,runtime)}return true},registerComponent(spec){if(!spec||typeof spec.id!=="string"||typeof spec.match!=="function"||typeof spec.wrap!=="function")throw new TypeError("Component registration requires id, match and wrap");const added=api.registerModuleHook({id:spec.id,match:spec.moduleMatch,transform(mod,id,require){const exports=mod.exports;const keys=exports&&typeof exports==="object"?["default",...Object.keys(exports)]:["default"];for(const key of new Set(keys)){let component;try{component=key==="default"?(exports&&exports.default||exports):exports[key]}catch(_){continue}if((typeof component!=="function"&&!(component&&typeof component==="object"&&(typeof component.render==="function"||component.type)))||!spec.match(component,id,exports))continue;const wrapped=spec.wrap(component,{moduleId:id,exports,require});if(typeof wrapped!=="function"&&!(wrapped&&typeof wrapped==="object"&&(typeof wrapped.render==="function"||wrapped.type)))throw new TypeError("Component wrapper must return a React component");if(wrapped===component)continue;try{if(key==="default")mod.exports=wrapped;else exports[key]=wrapped}catch(error){console.error("[Zalo component registry] export is not writable",id,key,error)}}}});if(typeof spec.moduleMatch==="function")for(const runtime of runtimes){const factories=runtime&&runtime.m;if(typeof runtime!=="function"||!factories||typeof factories!=="object")continue;for(const id of Object.keys(factories)){let factory;try{factory=factories[id]}catch(_){continue}if(typeof factory!=="function"||!spec.moduleMatch(id,factory))continue;try{runtime(id)}catch(error){console.warn("[Zalo component registry] matched component module could not be initialized",spec.id,id,error)}}}return added}};api.attach=(runtime)=>{if(typeof runtime==="function"&&!runtimes.has(runtime)){runtimes.add(runtime);if(runtime.c&&typeof runtime.c==="object")for(const key of Object.keys(runtime.c)){const mod=runtime.c[key];if(mod)apply(mod,key,runtime)}}return api};api.applyModule=apply;return api})()}`;

function findWebpackRuntime(root: SgNode): WebpackRuntime {
    const matches = [];
    for (const fn of root.findAll({ rule: { kind: 'function_declaration' } })) {
        const requireName = fn.field('name')?.text();
        const params = fn.field('parameters')?.namedChildren() ?? [];
        const moduleId = params[0]?.text();
        if (!requireName || !moduleId) continue;
        const calls = fn.findAll({ rule: { kind: 'call_expression' } }).filter((call) => {
            const callee = call.field('function');
            const args = call.field('arguments')?.namedChildren() ?? [];
            const target = callee?.field('object');
            return (
                callee?.field('property')?.text() === 'call' &&
                target?.kind() === 'subscript_expression' &&
                target.field('index')?.text() === moduleId &&
                args.length >= 4 &&
                args[3].text() === requireName &&
                args[1].kind() === 'identifier'
            );
        });
        if (calls.length !== 1) continue;
        const moduleName = calls[0].field('arguments').namedChildren()[1].text();
        const factoryName = calls[0].field('function')?.field('object')?.field('object')?.text();
        const cacheDeclarations = fn
            .findAll({ rule: { kind: 'variable_declarator' } })
            .filter((declaration) => {
                const value = declaration.field('value');
                const left = value?.field('left');
                const right = value?.field('right');
                return (
                    value?.kind() === 'assignment_expression' &&
                    left?.kind() === 'subscript_expression' &&
                    left.field('index')?.text() === moduleId &&
                    right?.kind() === 'object' &&
                    right.findAll({
                        rule: { kind: 'pair', has: { field: 'key', regex: '^exports$' } },
                    }).length === 1
                );
            });
        if (cacheDeclarations.length !== 1) continue;
        const cacheName = cacheDeclarations[0]
            .field('value')
            ?.field('left')
            ?.field('object')
            ?.text();
        if (!cacheName) continue;
        let depth = 0;
        for (let parent = fn.parent(); parent; parent = parent.parent()) depth++;
        matches.push({
            fn,
            requireName,
            moduleId,
            moduleName,
            factoryName,
            cacheName,
            factoryCall: calls[0],
            depth,
        });
    }
    if (!matches.length)
        throw new Error('Plugin component registry: webpack module runtime not found');
    matches.sort((a, b) => a.depth - b.depth);
    if (matches[1]?.depth === matches[0].depth)
        throw new Error(
            `Plugin component registry: ambiguous webpack module runtimes at depth ${matches[0].depth}`,
        );
    return matches[0];
}

function findRuntimeAttach(root: SgNode, runtime: WebpackRuntime): Attachment {
    // Webpack bundles commonly wrap the runtime in one large IIFE expression.
    // Restrict publication matching to the runtime's own statement block so
    // the outer bundle expression cannot shadow the real publication statement.
    const scope = runtime.fn.parent()?.range();
    const statements = root
        .findAll({ rule: { kind: 'expression_statement' } })
        .filter((statement) => {
            const parent = statement.parent()?.range();
            return (
                scope &&
                parent?.start.index === scope.start.index &&
                parent?.end.index === scope.end.index
            );
        });
    const hasAssignment = (statement: SgNode, property: string, value: string | null) => {
        const assignments = statement.findAll({ rule: { kind: 'assignment_expression' } });
        return assignments.some((assignment) => {
            const left = assignment.field('left');
            return (
                left?.kind() === 'member_expression' &&
                left.field('object')?.text() === runtime.requireName &&
                left.field('property')?.text() === property &&
                (value == null || assignment.field('right')?.text() === value)
            );
        });
    };
    const published = statements.filter(
        (statement) =>
            hasAssignment(statement, 'm', runtime.factoryName) ||
            hasAssignment(statement, 'c', runtime.cacheName),
    );
    if (
        published.some((statement) => hasAssignment(statement, 'm', runtime.factoryName)) &&
        published.some((statement) => hasAssignment(statement, 'c', runtime.cacheName))
    ) {
        return published.sort((a, b) => a.range().end.index - b.range().end.index).at(-1);
    }
    const expose = statements.filter((statement) => hasAssignment(statement, 'd', null));
    if (!expose.length)
        throw new Error(
            `Plugin component registry: cannot locate publication point for webpack runtime ${runtime.requireName}`,
        );
    const publication = expose.at(-1);
    return {
        replace: (value) => publication.replace(value),
        text: () =>
            `${publication.text()}${runtime.requireName}.c=${runtime.cacheName};${runtime.requireName}.m=${runtime.factoryName};`,
    };
}

function findSettingsAnchor(root: SgNode): SettingsAnchor | null {
    const matches = root
        .findAll({ rule: { kind: 'variable_declarator' } })
        .filter((declaration) => {
            const value = declaration.field('value');
            const callee = value?.field('function');
            const args = value?.field('arguments')?.namedChildren() ?? [];
            const callback = args[0];
            const hasStartsWith = callback
                ?.findAll({ rule: { kind: 'call_expression' } })
                .some((call) => {
                    const method = call.field('function');
                    return (
                        method?.kind() === 'member_expression' &&
                        method.field('property')?.text() === 'startsWith'
                    );
                });
            const hasIdBinding = callback
                ?.field('parameters')
                ?.findAll({ rule: { kind: 'property_identifier' } })
                .some((identifier) => identifier.text() === 'id');
            return (
                value?.kind() === 'call_expression' &&
                callee?.kind() === 'member_expression' &&
                callee.field('property')?.text() === 'find' &&
                callback?.kind() === 'arrow_function' &&
                hasStartsWith &&
                hasIdBinding
            );
        });
    if (matches.length > 1)
        throw new Error(
            `Plugin component registry: expected one native Settings menu anchor, found ${matches.length}`,
        );
    if (!matches.length) return null;
    const declaration = matches[0];
    let owner = declaration.parent();
    while (
        owner &&
        owner.kind() !== 'function_declaration' &&
        owner.kind() !== 'function_expression' &&
        owner.kind() !== 'arrow_function'
    )
        owner = owner.parent();
    if (!owner)
        throw new Error('Plugin component registry: Settings menu anchor has no owning function');
    const hooks = owner
        .findAll({ rule: { kind: 'member_expression' } })
        .filter((member) => ['useState', 'useEffect'].includes(member.field('property')?.text()));
    const reactAliases = [
        ...new Set(hooks.map((member) => member.field('object')?.text()).filter(Boolean)),
    ];
    if (
        !hooks.some((member) => member.field('property')?.text() === 'useState') ||
        !hooks.some((member) => member.field('property')?.text() === 'useEffect') ||
        reactAliases.length !== 1
    ) {
        throw new Error(
            'Plugin component registry: cannot identify a unique React hooks expression in Settings',
        );
    }
    let statement = declaration;
    while (
        statement &&
        statement.kind() !== 'lexical_declaration' &&
        statement.kind() !== 'variable_declaration'
    )
        statement = statement.parent();
    if (!statement)
        throw new Error(
            'Plugin component registry: Settings menu declaration is not a variable statement',
        );
    return {
        statement,
        react: reactAliases[0],
        items: declaration.field('value')?.field('function')?.field('object')?.text(),
    };
}

// The PC bundles are 17–23 MiB. Parsing the entire webpack bundle builds a
// multi-million-node tree even though this patch only edits the bootstrap
// runtime and (optionally) one Settings-menu declaration. Extract those scopes
// first and keep the full-file parser as the small-fixture path only.
function findWebpackRuntimeSnippet(source: string): {
    root: SgNode;
    block: SnippetBlock;
    runtime: WebpackRuntime;
} {
    const declarations = /function\s+([A-Za-z_$][\w$]*)\s*\(\s*([A-Za-z_$][\w$]*)\s*\)\s*\{/g;
    // Webpack 5 chunks inline the module table in the same function as the
    // runtime, so the enclosing scope can exceed the compact-bundle budget.
    // Retry with a larger cap before failing the build.
    for (const maxSnippetBytes of [512 * 1024, 4 * 1024 * 1024]) {
        declarations.lastIndex = 0;
        let match;
        while ((match = declarations.exec(source))) {
            const preview = source.slice(match.index, match.index + 4096);
            if (!preview.includes('.call(') || !preview.includes('exports')) continue;
            const block = extractEnclosingBlock(source, match.index, { levels: 1 });
            if (!block || block.snippet.length > maxSnippetBytes) continue;
            const root = parseAst(block.snippet);
            try {
                const runtime = findWebpackRuntime(root);
                return { root, block, runtime };
            } catch (_) {
                // This candidate's enclosing scope is not the webpack runtime; inspect
                // the next compact function scope without parsing the whole bundle.
            }
        }
    }
    throw new Error(
        'Plugin component registry: webpack module runtime not found in compact scopes',
    );
}

function findSettingsAnchorSnippet(source: string): {
    root: SgNode;
    block: SnippetBlock;
    anchor: SettingsAnchor;
} {
    const candidates = [];
    const pattern = /\.find\(\s*\(\s*\{\s*id\s*:\s*[A-Za-z_$][\w$]*\s*\}\s*\)\s*=>/g;
    let match;
    while ((match = pattern.exec(source))) {
        const startsWithIndex = source.indexOf('startsWith', match.index);
        if (startsWithIndex < 0) continue;
        const block = extractEnclosingBlock(source, startsWithIndex, { levels: 2 });
        if (!block || block.snippet.length > 512 * 1024) continue;
        const root = parseAst(block.snippet);
        const anchor = findSettingsAnchor(root);
        if (anchor) candidates.push({ root, block, anchor });
    }
    if (candidates.length !== 1) {
        throw new Error(
            `Plugin component registry: expected one compact native Settings menu scope, found ${candidates.length}`,
        );
    }
    return candidates[0];
}

function transformWebpackBundle(
    source: string,
    {
        settings = false,
        root: parsedRoot,
        settingsAnchor: parsedSettingsAnchor,
    }: {
        settings?: boolean;
        root?: SgNode;
        settingsAnchor?: SettingsAnchor | null;
    } = {},
): { content: string; status: 'patched' | 'already' } {
    if (typeof source !== 'string') throw new TypeError('Bundle source must be a string');
    const markerCount = source.split(MARKER).length - 1;
    const useSnippets = !parsedRoot && source.length > 1024 * 1024;
    const runtimeContext: {
        root: SgNode;
        block: SnippetBlock | null;
        runtime?: WebpackRuntime;
    } = useSnippets
        ? findWebpackRuntimeSnippet(source)
        : { root: parsedRoot || parseAst(source), block: null };
    const root = runtimeContext.root;
    const runtime = runtimeContext.runtime || findWebpackRuntime(root);
    if (markerCount > 1) throw new Error('Duplicate plugin registry markers; refusing to continue');
    if (markerCount === 1) {
        if (source.includes('applyModule(__zaloPluginModule'))
            throw new Error(
                'Existing plugin registry is an intermediate patch; only original Zalo bundles are supported',
            );
        new vm.Script(source);
        const calls = root.findAll({ rule: { kind: 'call_expression' } });
        const hasCall = (method, args) =>
            calls.some((call) => {
                const fn = call.field('function');
                return (
                    fn?.kind() === 'member_expression' &&
                    fn.field('property')?.text() === method &&
                    fn.field('object')?.text().includes('ZaloPluginRegistry') &&
                    (call.field('arguments')?.namedChildren() ?? [])
                        .map((arg) => arg.text())
                        .join(',') === args.join(',')
                );
            });
        if (
            !source.includes('api.applyModule=apply') ||
            !hasCall('attach', [runtime.requireName]) ||
            !hasCall('applyModule', [runtime.moduleName, runtime.moduleId, runtime.requireName]) ||
            (settings && !source.includes('__pluginSettingsRevision'))
        ) {
            throw new Error('Existing plugin registry does not match current implementation');
        }
        return { content: source, status: 'already' };
    }
    const attach = findRuntimeAttach(root, runtime);
    const settingsContext = settings && useSnippets ? findSettingsAnchorSnippet(source) : null;
    const settingsAnchor = settings
        ? parsedSettingsAnchor || settingsContext?.anchor || findSettingsAnchor(root)
        : null;
    if (settings && !settingsAnchor)
        throw new Error('Plugin component registry: native Settings menu anchor not found');
    const beforeRuntime = runtime.fn.prev();
    if (!beforeRuntime)
        throw new Error(
            'Plugin component registry: cannot place registry before the webpack runtime',
        );
    const edits = [
        beforeRuntime.replace(`${beforeRuntime.text()};${INJECT}`),
        runtime.factoryCall.replace(
            `${runtime.factoryCall.text()},window.ZaloPluginRegistry&&window.ZaloPluginRegistry.applyModule(${runtime.moduleName},${runtime.moduleId},${runtime.requireName})`,
        ),
        attach.replace(
            `${attach.text()}window.ZaloPluginRegistry&&window.ZaloPluginRegistry.attach(${runtime.requireName});`,
        ),
    ];
    const settingsEdits = [];
    if (settingsAnchor) {
        const inject = SETTINGS_INJECT.replaceAll('s.a', settingsAnchor.react).replace(
            /\bte\b/g,
            settingsAnchor.items,
        );
        settingsEdits.push(
            settingsAnchor.statement.replace(`${inject}${settingsAnchor.statement.text()}`),
        );
    }
    let updated;
    if (!useSnippets) {
        updated = applyEdits(root, [...edits, ...settingsEdits]);
    } else {
        const replacements = [{ block: runtimeContext.block, content: applyEdits(root, edits) }];
        if (settingsContext && settingsEdits.length) {
            replacements.push({
                block: settingsContext.block,
                content: applyEdits(settingsContext.root, settingsEdits),
            });
        }
        replacements.sort((a, b) => b.block.start - a.block.start);
        for (let i = 1; i < replacements.length; i++) {
            if (replacements[i - 1].block.start < replacements[i].block.end) {
                throw new Error(
                    'Plugin component registry: runtime and Settings AST scopes overlap',
                );
            }
        }
        updated = source;
        for (const replacement of replacements) {
            updated =
                updated.slice(0, replacement.block.start) +
                replacement.content +
                updated.slice(replacement.block.end);
        }
    }
    new vm.Script(updated);
    if (
        updated.split(MARKER).length - 1 !== 1 ||
        !updated.includes(`attach(${runtime.requireName})`) ||
        !updated.includes(
            `applyModule(${runtime.moduleName},${runtime.moduleId},${runtime.requireName})`,
        )
    ) {
        throw new Error(
            `Plugin component registry AST postconditions failed (marker=${updated.includes(MARKER)}, attach=${updated.includes(`attach(${runtime.requireName})`)}, apply=${updated.includes(`applyModule(${runtime.moduleName},${runtime.moduleId},${runtime.requireName})`)})`,
        );
    }
    return { content: updated, status: 'patched' };
}

function patchLazyContent(source: string) {
    return transformWebpackBundle(source, { settings: true });
}

function patchContent(source: string) {
    return transformWebpackBundle(source, { settings: true });
}

function patchRenderContent(source: string) {
    return transformWebpackBundle(source);
}

function patchLazyWorkerContent(source: string) {
    return transformWebpackBundle(source);
}

function findTarget(directory: string = APP_PC_DIST): string {
    const files = fs.readdirSync(directory).filter((name) => /^compact-app-pc\..+\.js$/.test(name));
    if (files.length !== 1)
        throw new Error(`Expected one compact-app-pc bundle, found ${files.length}`);
    return path.join(directory, files[0]);
}

function findRenderTarget(directory: string = APP_PC_DIST, entries?: string[]): string {
    const files = (entries || fs.readdirSync(directory)).filter((name) =>
        /^render\..+\.js$/.test(name),
    );
    if (files.length !== 1) throw new Error(`Expected one render bundle, found ${files.length}`);
    return path.join(directory, files[0]);
}

function patchRenderBundle(
    directory: string = APP_PC_DIST,
    entries?: string[],
): { file: string; status: 'patched' | 'already' } {
    const renderFile = findRenderTarget(directory, entries);
    const result = patchRenderContent(fs.readFileSync(renderFile, 'utf8'));
    if (result.status === 'patched') {
        fs.writeFileSync(renderFile, result.content, 'utf8');
    }
    logger.info(
        'Zalo renderer plugin component registry ' +
            result.status +
            ': ' +
            path.basename(renderFile),
    );
    return { file: renderFile, status: result.status };
}

function main(directory: string = APP_PC_DIST) {
    const renderResult = patchRenderBundle(directory);

    const file = findTarget(directory);
    const result = patchContent(fs.readFileSync(file, 'utf8'));
    if (result.status === 'patched') fs.writeFileSync(file, result.content, 'utf8');
    logger.info(
        'Zalo generic plugin component registry ' + result.status + ': ' + path.basename(file),
    );

    const lazyDirectory = path.join(directory, 'lazy');
    if (fs.existsSync(lazyDirectory)) {
        const workerFiles = fs
            .readdirSync(lazyDirectory)
            .filter(
                (name) =>
                    name.startsWith('default-login-main-startup-shared-worker.') &&
                    name.endsWith('.js'),
            );
        for (const name of workerFiles) {
            const workerFile = path.join(lazyDirectory, name);
            const source = fs.readFileSync(workerFile, 'utf8');
            const root = parseAst(source);
            const settingsAnchor = findSettingsAnchor(root);
            const workerResult = transformWebpackBundle(source, {
                settings: !!settingsAnchor,
                root,
                settingsAnchor,
            });
            if (workerResult.status === 'patched')
                fs.writeFileSync(workerFile, workerResult.content, 'utf8');
            logger.info(
                'Zalo ' +
                    (settingsAnchor
                        ? 'native Settings menu integration '
                        : 'generic plugin component registry ') +
                    workerResult.status +
                    ': ' +
                    name,
            );
        }
    }
    return {
        file,
        status: result.status,
        renderFile: renderResult.file,
        renderStatus: renderResult.status,
    };
}

if (require.main === module) {
    try {
        main();
    } catch (error) {
        logger.error(error.message);
        process.exitCode = 1;
    }
}

module.exports = {
    main,
    patchContent,
    patchRenderContent,
    patchRenderBundle,
    patchLazyContent,
    patchLazyWorkerContent,
    findTarget,
    findRenderTarget,
    MARKER,
    INJECT,
    SETTINGS_INJECT,
};
