/**
 * orc's application id: the Windows installer's appId (forge.config.ts) and
 * the AppUserModelID main.ts declares. They must match, or Windows does not
 * tie the running app to its Start menu shortcut (taskbar grouping, pinning,
 * notifications).
 */
export const APP_ID = "dev.orc.desktop";

/**
 * The AppUserModelID of a development run. Under APP_ID, Windows would group it
 * with an installed orc on the taskbar and show that one's icon.
 */
export const DEV_APP_ID = `${APP_ID}.development`;

/**
 * The Windows installer's GUID, its uninstall registry key. electron-builder
 * derives one from the appId unless given one; this is the GUID the first
 * releases installed under, pinned so a new installer upgrades them in place
 * instead of installing a second orc beside them. Never change it.
 */
export const INSTALLER_GUID = "f95cdbe6-7546-52ca-bcab-3f0a14fbc335";
