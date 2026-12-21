// @ts-nocheck
const { execSync } = require('child_process');
const fs = require('fs');
const https = require('https');
const logger = require('./utils/logger');
const { buildCommit } = require('./utils/build-commit');

const { ZADARK_VENDOR_DIR: ZADARK_DIR } = require('./utils/paths');

const RELEASES_PER_PAGE = 100;
const REQUEST_TIMEOUT_MS = 15000;
const RETRY_DELAYS_MS = [1000, 2000];
const REQUIRED_ARCHES = ['x86_64', 'aarch64'];
const ZADARK_ASSET_PATTERN =
    /^Zalo-([0-9.]+)\+ZaDark-([0-9.]+)-([0-9a-fA-F]{7,})-(x86_64|aarch64)\.AppImage$/;
const ORIGINAL_ASSET_PATTERN =
    /^Zalo-([0-9.]+)-Original-([0-9a-fA-F]{7,})-(x86_64|aarch64)\.AppImage$/;

function sleep(ms) {
    const { promise, resolve } = Promise.withResolvers();
    setTimeout(resolve, ms);
    return promise;
}

function releaseRequestHeaders() {
    const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN;
    return {
        Accept: 'application/vnd.github+json',
        'User-Agent': 'zalo-for-linux-ci',
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
    };
}

function addArch(map, key, arch) {
    let arches = map.get(key);
    if (!arches) {
        arches = new Set();
        map.set(key, arches);
    }
    arches.add(arch);
}

/**
 * Return `${zalo}+${zadark}+${commit}` combinations that have both variants and
 * both Linux architectures in the same GitHub release. Partial releases must
 * never count as existing, otherwise a missing aarch64/x86_64 asset would make
 * the workflow skip forever.
 */
function extractCompleteCombinations(releases) {
    const complete = new Set();
    if (!Array.isArray(releases)) return [];

    for (const release of releases) {
        if (!release || !Array.isArray(release.assets)) continue;

        const zadarkByCombo = new Map();
        const originalByZaloCommit = new Map();

        for (const asset of release.assets) {
            if (!asset || typeof asset.name !== 'string') continue;

            const zadarkMatch = ZADARK_ASSET_PATTERN.exec(asset.name);
            if (zadarkMatch) {
                const combo = `${zadarkMatch[1]}+${zadarkMatch[2]}+${zadarkMatch[3]}`;
                addArch(zadarkByCombo, combo, zadarkMatch[4]);
                continue;
            }

            const originalMatch = ORIGINAL_ASSET_PATTERN.exec(asset.name);
            if (originalMatch) {
                addArch(
                    originalByZaloCommit,
                    `${originalMatch[1]}:${originalMatch[2]}`,
                    originalMatch[3],
                );
            }
        }

        for (const [combo, zadarkArches] of zadarkByCombo) {
            const [zaloVersion, , commitHash] = combo.split('+');
            const originalArches = originalByZaloCommit.get(`${zaloVersion}:${commitHash}`);
            if (
                originalArches &&
                REQUIRED_ARCHES.every((arch) => zadarkArches.has(arch) && originalArches.has(arch))
            ) {
                complete.add(combo);
            }
        }
    }

    return Array.from(complete);
}

function requestReleasePage(page, headers, get, repository) {
    const { promise, resolve, reject } = Promise.withResolvers();
    const [owner, repo] = String(repository || '').split('/');
    const options = {
        hostname: 'api.github.com',
        path: `/repos/${owner}/${repo}/releases?per_page=${RELEASES_PER_PAGE}&page=${page}`,
        headers,
    };

    let request;
    try {
        request = get(options, (response) => {
            let data = '';
            response.on('data', (chunk) => {
                data += chunk;
            });
            response.on('error', (error) => {
                const wrapped = new Error(`GitHub releases API response failed: ${error.message}`);
                wrapped.retryable = true;
                reject(wrapped);
            });
            response.on('end', () => {
                const status = response.statusCode;
                if (status !== 200) {
                    let message = '';
                    try {
                        const parsed = JSON.parse(data);
                        if (parsed && typeof parsed.message === 'string') {
                            message = ` ${parsed.message}`;
                        }
                    } catch (_) {
                        /* keep status only */
                    }
                    const error = new Error(`GitHub releases API failed: HTTP ${status}${message}`);
                    error.statusCode = status;
                    error.retryable = status === 429 || status >= 500;
                    reject(error);
                    return;
                }

                let releases;
                try {
                    releases = JSON.parse(data);
                } catch (_) {
                    const error = new Error('GitHub releases API returned invalid JSON');
                    error.retryable = false;
                    reject(error);
                    return;
                }
                if (!Array.isArray(releases)) {
                    const error = new Error('GitHub releases API returned a non-array response');
                    error.retryable = false;
                    reject(error);
                    return;
                }
                resolve(releases);
            });
        });
    } catch (error) {
        const wrapped = new Error(`GitHub releases API request failed: ${error.message}`);
        wrapped.retryable = true;
        reject(wrapped);
        return promise;
    }

    request.on('error', (error) => {
        const wrapped = new Error(`GitHub releases API request failed: ${error.message}`);
        wrapped.retryable = true;
        reject(wrapped);
    });
    request.setTimeout(REQUEST_TIMEOUT_MS, () => {
        request.destroy();
        const error = new Error('GitHub releases API request timed out');
        error.retryable = true;
        reject(error);
    });
    request.end();
    return promise;
}

async function fetchReleasePages({
    get = https.get,
    headers = releaseRequestHeaders(),
    repository = process.env.GITHUB_REPOSITORY,
    retryDelays = RETRY_DELAYS_MS,
    sleepFn = sleep,
} = {}) {
    const [owner, repo] = String(repository || '').split('/');
    if (!owner || !repo) {
        throw new Error('GITHUB_REPOSITORY is required to list release combinations');
    }
    const releases = [];
    for (let page = 1; ; page++) {
        let pageItems;
        for (let attempt = 0; attempt <= retryDelays.length; attempt++) {
            try {
                pageItems = await requestReleasePage(page, headers, get, repository);
                break;
            } catch (error) {
                if (error.retryable === false || attempt === retryDelays.length) {
                    throw error;
                }
                await sleepFn(retryDelays[attempt]);
            }
        }
        releases.push(...pageItems);
        if (pageItems.length < RELEASES_PER_PAGE) break;
    }
    return releases;
}

async function getExistingCombinations(options = {}) {
    const releases = await fetchReleasePages(options);
    return extractCompleteCombinations(releases);
}

function appendGithubOutput(key, value) {
    if (!process.env.GITHUB_OUTPUT) {
        throw new Error('GITHUB_OUTPUT is required for --ci-decide');
    }
    fs.appendFileSync(process.env.GITHUB_OUTPUT, `${key}=${value}\n`);
}

async function ciDecide() {
    const targetZaloVersion = process.env.ZALO_VERSION || (await getLatestZaloVersion());
    const targetZaDarkVersion = process.env.ZADARK_VERSION || (await getLatestZaDarkVersion());
    const targetCommit = buildCommit();
    const targetCombo = `${targetZaloVersion}+${targetZaDarkVersion}+${targetCommit}`;

    logger.info('GitHub Actions detected - checking existing combinations');
    const existingCombos = await getExistingCombinations();
    logger.info(`Found ${existingCombos.length} existing combinations in releases`);

    const isExist = existingCombos.includes(targetCombo);
    const build = !isExist;
    if (isExist) {
        logger.info(`Workflow decision: skip (found ${targetCombo})`);
    } else {
        logger.info(`Workflow decision: build (missing ${targetCombo})`);
    }

    appendGithubOutput('zalo_version', targetZaloVersion);
    appendGithubOutput('zadark_version', targetZaDarkVersion);
    appendGithubOutput('build', build ? 'true' : 'false');

    logger.dim(`ZALO_VERSION=${targetZaloVersion}`);
    logger.dim(`ZADARK_VERSION=${targetZaDarkVersion}`);
    return { targetZaloVersion, targetZaDarkVersion, build };
}

async function main() {
    try {
        // Get all required versions
        const targetZaloVersion = process.env.ZALO_VERSION || (await getLatestZaloVersion());
        const targetZaDarkVersion = process.env.ZADARK_VERSION || (await getLatestZaDarkVersion());

        process.env.ZALO_VERSION = targetZaloVersion;
        process.env.ZADARK_VERSION = targetZaDarkVersion;

        // Only check combinations in GitHub Actions
        if (process.env.GITHUB_ACTIONS) {
            logger.info('GitHub Actions detected - checking existing combinations');

            const targetCommit = buildCommit();
            if (process.env.GITHUB_ENV) {
                fs.appendFileSync(process.env.GITHUB_ENV, `COMMIT_HASH=${targetCommit}\n`);
            }

            // Check existing combinations in releases
            const existingCombo = await getExistingCombinations();
            logger.info(`Found ${existingCombo.length} existing combinations in releases`);

            // Check if combination already exists
            const targetCombo = `${targetZaloVersion}+${targetZaDarkVersion}+${targetCommit}`;
            const isExist = existingCombo.includes(targetCombo);

            if (isExist) {
                logger.info(`Workflow decision: skip (found ${targetCombo})`);
                process.env.BUILD = 'false';
            } else {
                logger.info(`Workflow decision: build (missing ${targetCombo})`);
                process.env.BUILD = 'true';
            }
        }

        // Output for CI/scripts
        logger.dim(`ZALO_VERSION=${process.env.ZALO_VERSION}`);
        logger.dim(`ZADARK_VERSION=${process.env.ZADARK_VERSION}`);
        if (process.env.BUILD) logger.dim(`BUILD=${process.env.BUILD}`);
    } catch (error) {
        logger.error('Version check failed:', error.message);
        process.exit(1);
    }
}

async function getLatestZaloVersion() {
    return new Promise((resolve, reject) => {
        const request = https.get(
            'https://zalo.me/download/zalo-pc?utm=90000',
            {
                headers: {
                    'User-Agent':
                        'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36',
                },
            },
            (response) => {
                // Node 19+ keeps sockets alive by default, which would make the one-shot
                // --print-zalo-version run linger until the 10s timeout below.
                response.destroy();

                if (response.statusCode === 302 || response.statusCode === 301) {
                    const redirectUrl = response.headers.location;
                    if (redirectUrl && redirectUrl.includes('.dmg')) {
                        const match = redirectUrl.match(/ZaloSetup-universal-([0-9.]+)\.dmg/);
                        if (match) {
                            resolve(match[1]);
                        } else {
                            reject(new Error('Could not parse version from DMG URL'));
                        }
                    } else {
                        reject(new Error('Redirect URL is not a DMG file'));
                    }
                    return;
                }
                reject(new Error(`Unexpected HTTP ${response.statusCode}`));
            },
        );

        request.on('error', reject);
        request.setTimeout(10000, () => {
            request.destroy();
            reject(new Error('Request timeout'));
        });
    });
}

async function getLatestZaDarkVersion() {
    return new Promise((resolve, reject) => {
        try {
            // First ensure submodule is initialized and updated
            execSync('git submodule update --init --recursive --remote', {
                stdio: 'pipe',
            });

            execSync('git fetch --tags', {
                cwd: ZADARK_DIR,
                stdio: 'pipe',
            });

            // Get latest tag from submodule
            const latestTag = execSync('git tag --sort=-version:refname | head -1', {
                cwd: ZADARK_DIR,
                encoding: 'utf8',
                stdio: 'pipe',
            }).trim();

            if (latestTag) {
                resolve(latestTag);
            } else {
                reject(new Error('No ZaDark tags found'));
            }
        } catch (error) {
            reject(new Error(`Could not get ZaDark version: ${error.message}`));
        }
    });
}

if (require.main === module) {
    if (process.argv.includes('--print-zalo-version')) {
        // Used to key caches on the installer version without touching outputs.
        getLatestZaloVersion()
            .then((version) => console.log(version))
            .catch((error) => {
                logger.error('Could not resolve Zalo version:', error.message);
                process.exit(1);
            });
    } else if (process.argv.includes('--ci-decide')) {
        ciDecide().catch((error) => {
            logger.error('Version check failed:', error.message);
            process.exit(1);
        });
    } else {
        main();
    }
}

module.exports = {
    main,
    ciDecide,
    getLatestZaloVersion,
    extractCompleteCombinations,
    fetchReleasePages,
    getExistingCombinations,
};
