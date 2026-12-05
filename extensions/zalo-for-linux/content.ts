// @ts-nocheck
'use strict';

// On Linux, present zalo.me/pc as Windows 11 so Zalo's own Windows download
// button appears with its native markup, styling, and click behavior. Only the
// OS part of the UA changes; browser name and version stay untouched.
(() => {
    const realUA = navigator.userAgent || '';
    if (!/Linux/i.test(realUA) || /Android/i.test(realUA) || /CrOS/i.test(realUA)) return;

    const LINUX_URL =
        'https://github.com/VN-Linux-Family/zalo-for-linux/blob/main/docs/user/README.vi.md#-b%E1%BA%AFt-%C4%91%E1%BA%A7u-nhanh';

    // Windows 11 reports "Windows NT 10.0" in the UA; the 11 is carried by the
    // Client Hints platform version. Keep the browser token untouched.
    function windowsUA(ua) {
        if (/Firefox\//.test(ua)) {
            const rv = (ua.match(/rv:([\d.]+)/) || [])[1];
            const platform = rv
                ? `Windows NT 10.0; Win64; x64; rv:${rv}`
                : 'Windows NT 10.0; Win64; x64';
            return ua.replace(/\([^)]*Linux[^)]*\)/, `(${platform})`);
        }
        return ua.replace(/\([^)]*Linux[^)]*\)/, '(Windows NT 10.0; Win64; x64)');
    }

    const fakeUA = windowsUA(realUA);
    if (fakeUA === realUA) return;

    function override(target, property, value) {
        try {
            Object.defineProperty(target, property, {
                configurable: true,
                get: () => value,
            });
        } catch (_) {
            // Leave the original property if the browser makes it non-configurable.
        }
    }

    override(navigator, 'userAgent', fakeUA);
    override(navigator, 'appVersion', fakeUA.replace(/^Mozilla\//, ''));
    override(navigator, 'platform', 'Win32');
    override(navigator, 'oscpu', 'Windows NT 10.0; Win64; x64');

    function setDownloadLink() {
        const win = document.getElementById('windows');
        if (!win) return;
        if (win.getAttribute('href') !== LINUX_URL) win.setAttribute('href', LINUX_URL);
        if (win.getAttribute('target') !== '_blank') win.setAttribute('target', '_blank');
        win.setAttribute('rel', 'noopener');
    }

    const HEADING_FROM = /Windows,\s*Mac OS,\s*Web/;
    const HEADING_TO = 'Windows, Linux (Unofficial), Mac OS, Web';

    function addLinuxToHeading() {
        for (const heading of document.querySelectorAll('h2')) {
            if (!heading.textContent.includes('Zalo PC')) continue;
            if (!HEADING_FROM.test(heading.textContent)) continue;
            heading.textContent = heading.textContent.replace(HEADING_FROM, HEADING_TO);
        }
    }

    const isPc = location.pathname === '/pc' || location.pathname.startsWith('/pc/');
    if (isPc) {
        document.addEventListener('click', (event) => {
            const win = event.target instanceof Element ? event.target.closest('#windows') : null;
            if (!win || event.detail === 0) return; // keep keyboard focus visible
            setTimeout(() => win.blur(), 0);
        });

        const observer = new MutationObserver(() => {
            setDownloadLink();
            addLinuxToHeading();
        });
        observer.observe(document, {
            childList: true,
            subtree: true,
            characterData: true,
            attributes: true,
            attributeFilter: ['href'],
        });
        setDownloadLink();
        addLinuxToHeading();
    }
})();
