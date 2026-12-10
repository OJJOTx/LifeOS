# LifeOS Browser Companion (Chrome / Edge MV3)

Tracks only the selected active tab of the focused browser window via `chrome.tabs`, `chrome.windows`, `chrome.alarms`, and `chrome.runtime.sendNativeMessage`. Never accesses `chrome.history`, never reads page DOM/content, and replaces incognito tabs with neutral `{ incognito: true }`.

## Build

```powershell
npm install
npm run build
```

## Install Native Messaging Host (Opt-in)

After loading unpacked `integrations/browser/` in Chrome or Edge and noting its Extension ID:

```powershell
lifeos.exe native-host install-manifest --browser chrome --extension-id <EXTENSION_ID>
```
