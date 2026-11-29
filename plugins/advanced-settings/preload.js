'use strict';

require('../userscripts/preload');
const { contextBridge, ipcRenderer } = require('electron');
const localeMessages = require('./locale.json').messages;

contextBridge.exposeInMainWorld('linuxSettings', {
  localeMessages,
  translate: (key, locale) => { const entry = localeMessages['advanced-settings.' + key]; return entry ? entry[(locale === 'en' ? 'en' : 'vi')] : key; },
  get: () => ipcRenderer.invoke('linux-settings:get'),
  onLanguageUpdate: (callback) => {
    if (typeof callback !== 'function') return;
    ipcRenderer.on('linux-settings:language-update', (_event, locale) => callback(locale));
  }
});
