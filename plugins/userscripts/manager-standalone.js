(function () {
'use strict';

let localeRevision = 0;
let currentLocale = 'vi';

function applyLocale(locale) {
  if (locale !== 'vi' && locale !== 'en') return;
  currentLocale = locale;
  localeRevision += 1;
  document.documentElement.lang = locale;
  const translate = (key) => window.userscripts.translate(key, currentLocale);
  document.querySelectorAll('[data-i18n]').forEach((element) => {
    element.textContent = translate(element.getAttribute('data-i18n'));
  });
  document.querySelectorAll('[data-i18n-placeholder]').forEach((element) => {
    element.placeholder = translate(element.getAttribute('data-i18n-placeholder'));
  });
  document.querySelectorAll('[data-i18n-aria-label]').forEach((element) => {
    element.setAttribute('aria-label', translate(element.getAttribute('data-i18n-aria-label')));
  });
  document.title = translate('managerBrand');
}

if (window.linuxSettings && typeof window.linuxSettings.onLanguageUpdate === 'function') {
  window.linuxSettings.onLanguageUpdate(applyLocale);
}

applyLocale(currentLocale);

if (window.linuxSettings && typeof window.linuxSettings.get === 'function') {
  const initialRevision = localeRevision;
  window.linuxSettings.get().then((settings) => {
    if (localeRevision === initialRevision && settings) applyLocale(settings.locale);
  }).catch((error) => console.warn('[userscripts] Cannot read initial locale:', error.message));
}
})();
