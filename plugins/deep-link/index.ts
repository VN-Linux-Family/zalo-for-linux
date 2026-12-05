'use strict';

// Zalo's own main bundle only parses a launch URL that follows a literal "--"
// argument, and only forwards zalo://<domain>/... URLs to its renderer.
// Linux launchers pass the URL without "--"; browsers and the web use the
// public https://zalo.me/... form. Normalize every supported form into one of
// the two flows Zalo already understands:
//   zalo://conversation/?<term>=<value>  -> z-uri-open-conv
//   zalo://zalo.me/<path>                -> z-uri-request
// Anything else is left alone.

const ZALO_HOSTS = new Set(['zalo.me', 'chat.zalo.me', 'zaloapp.com', 'chat.zaloapp.com']);
const CONVERSATION_PROTOCOL = /^zalo:?\/\/conversation\/?\?(phone|username|id)=(.+)$/i;
const PATH_WITH_SLASH = /^\/(g|alias|phone)\/(.+)$/i;
const PATH_WITH_EQUALS = /^\/(g|alias|phone)=(.+)$/i;
const NUMERIC_PATH = /^\/(\d{8,13})$/;
const CREATE_GROUP_PATH = /^\/creategroup(?:\/|$)/i;
const BARE_PHONE_PATH = /^\/\+?(\d+)$/;
const USERNAME_PATH = /^\/(.+)$/;

function normalizePath(pathname) {
    return pathname.replace(/^\/+/, '/');
}

function normalizeHostedPath(url) {
    const path = normalizePath(url.pathname);
    const suffix = `${url.search}${url.hash}`;
    let match;

    if ((match = path.match(PATH_WITH_EQUALS))) {
        return `zalo://zalo.me/${match[1].toLowerCase()}/${match[2]}${suffix}`;
    }
    if ((match = path.match(PATH_WITH_SLASH))) {
        const type = match[1].toLowerCase();
        const value = type === 'phone' ? match[2].replace(/^\+/, '') : match[2];
        return `zalo://zalo.me/${type}/${value}${suffix}`;
    }
    if (CREATE_GROUP_PATH.test(path)) {
        return `zalo://zalo.me/creategroup${suffix}`;
    }
    if ((match = path.match(NUMERIC_PATH))) {
        return `zalo://zalo.me/phone/${match[1]}${suffix}`;
    }
    return null;
}

function normalizeDeepLink(value) {
    if (typeof value !== 'string' || value.length === 0) return null;

    let url;
    try {
        url = new URL(value);
    } catch (_) {
        return null;
    }

    const host = url.hostname.toLowerCase();

    if (url.protocol === 'zalo:') {
        if (host === 'conversation') {
            const match = value.match(CONVERSATION_PROTOCOL);
            if (!match || !match[2]) return null;
            return `zalo://conversation/?${match[1].toLowerCase()}=${match[2]}`;
        }
        if (host === 'phone') {
            const match = normalizePath(url.pathname).match(BARE_PHONE_PATH);
            return match ? `zalo://zalo.me/phone/${match[1]}` : null;
        }
        if (host === 'username') {
            const match = normalizePath(url.pathname).match(USERNAME_PATH);
            if (!match) return null;
            let name;
            try {
                name = decodeURIComponent(match[1]);
            } catch (_) {
                return null;
            }
            return name ? `zalo://conversation/?username=${name}` : null;
        }
        if (ZALO_HOSTS.has(host)) return normalizeHostedPath(url);
        return null;
    }

    if (url.protocol === 'http:' || url.protocol === 'https:') {
        if (!ZALO_HOSTS.has(host)) return null;
        return normalizeHostedPath(url);
    }

    return null;
}

// Mutates the argument array in place so Zalo's parser sees
// ["--", "zalo://..."]. Returns the normalized URL, or null when the command
// line carries nothing Zalo's deep-link flow can open.
function prepareArguments(args) {
    if (!Array.isArray(args)) return null;

    for (let index = 0; index < args.length; index++) {
        const normalized = normalizeDeepLink(args[index]);
        if (!normalized) continue;
        args[index] = normalized;
        if (index === 0 || args[index - 1] !== '--') args.splice(index, 0, '--');
        return normalized;
    }

    return null;
}

module.exports = { normalizeDeepLink, prepareArguments };
