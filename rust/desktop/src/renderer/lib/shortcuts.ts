/**
 * Panel shortcuts: Ctrl+B (Cmd+B on macOS) shows or hides the project
 * sidebar on the left; adding Shift does the same for the chat's details rail
 * on the right.
 */

export type PanelShortcut = "sidebar" | "details";

type KeyLike = Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey" | "isComposing">;

export const isMac = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform);

export function shortcutLabel(panel: PanelShortcut, mac = isMac): string {
	if (panel === "sidebar") return mac ? "⌘B" : "Ctrl+B";
	return mac ? "⇧⌘B" : "Ctrl+Shift+B";
}

/** Ctrl (Cmd on macOS) and the letter, nothing else. */
function modLetter(e: KeyLike, letter: string, mac: boolean): boolean {
	if (e.key.toLowerCase() !== letter || e.altKey || e.shiftKey || e.isComposing) return false;
	return mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
}

/** Ctrl+K (Cmd+K on macOS) opens the command palette: find a chat or run an action. */
export const paletteShortcutLabel = (mac = isMac) => (mac ? "⌘K" : "Ctrl+K");
export const isPaletteShortcut = (e: KeyLike, mac = isMac) => modLetter(e, "k", mac);

/** Ctrl+N (Cmd+N on macOS) opens the new-chat composer. */
export const newChatShortcutLabel = (mac = isMac) => (mac ? "⌘N" : "Ctrl+N");
export const isNewChatShortcut = (e: KeyLike, mac = isMac) => modLetter(e, "n", mac);

/** Ctrl+, (Cmd+, on macOS) opens Settings. */
export function settingsShortcutLabel(mac = isMac): string {
	return mac ? "⌘," : "Ctrl+,";
}

export function isSettingsShortcut(e: KeyLike, mac = isMac): boolean {
	if (e.key !== "," || e.altKey || e.shiftKey || e.isComposing) return false;
	return mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
}

/** Which panel a key press toggles, if any. */
export function panelShortcut(e: KeyLike, mac = isMac): PanelShortcut | null {
	if (e.key.toLowerCase() !== "b" || e.altKey || e.isComposing) return null;
	if (!(mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey)) return null;
	return e.shiftKey ? "details" : "sidebar";
}
