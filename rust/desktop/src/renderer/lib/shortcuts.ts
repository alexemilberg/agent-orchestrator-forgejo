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

export const paletteShortcutLabel = (mac = isMac) => (mac ? "⌘K" : "Ctrl+K");

/** Ctrl+K (Cmd+K on macOS) opens the command palette. */
export function isPaletteShortcut(e: KeyLike, mac = isMac): boolean {
	if (e.key.toLowerCase() !== "k" || e.altKey || e.shiftKey || e.isComposing) return false;
	return mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
}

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
