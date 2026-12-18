import { describe, expect, it } from "vitest";
import { isNewChatShortcut, isPaletteShortcut, isSettingsShortcut, newChatShortcutLabel, panelShortcut, settingsShortcutLabel, shortcutLabel } from "./shortcuts";

const key = (over: Partial<Parameters<typeof panelShortcut>[0]>) => ({
	key: "b",
	ctrlKey: false,
	metaKey: false,
	shiftKey: false,
	altKey: false,
	isComposing: false,
	...over,
});

describe("panelShortcut", () => {
	it("maps Ctrl+B to the sidebar and Ctrl+Shift+B to the details rail", () => {
		expect(panelShortcut(key({ ctrlKey: true }), false)).toBe("sidebar");
		expect(panelShortcut(key({ key: "B", ctrlKey: true, shiftKey: true }), false)).toBe("details");
	});

	it("uses Cmd on macOS and ignores Ctrl there", () => {
		expect(panelShortcut(key({ metaKey: true }), true)).toBe("sidebar");
		expect(panelShortcut(key({ key: "B", metaKey: true, shiftKey: true }), true)).toBe("details");
		expect(panelShortcut(key({ ctrlKey: true }), true)).toBeNull();
	});

	it("ignores other keys and modifiers", () => {
		expect(panelShortcut(key({}), false)).toBeNull();
		expect(panelShortcut(key({ key: "n", ctrlKey: true }), false)).toBeNull();
		expect(panelShortcut(key({ ctrlKey: true, altKey: true }), false)).toBeNull();
		expect(panelShortcut(key({ ctrlKey: true, metaKey: true }), false)).toBeNull();
		expect(panelShortcut(key({ ctrlKey: true, isComposing: true }), false)).toBeNull();
	});
});

describe("isPaletteShortcut", () => {
	it("matches Ctrl+K, or Cmd+K on macOS, and nothing else", () => {
		expect(isPaletteShortcut(key({ key: "k", ctrlKey: true }), false)).toBe(true);
		expect(isPaletteShortcut(key({ key: "K", metaKey: true }), true)).toBe(true);
		expect(isPaletteShortcut(key({ key: "k", ctrlKey: true }), true)).toBe(false);
		expect(isPaletteShortcut(key({ key: "k", ctrlKey: true, shiftKey: true }), false)).toBe(false);
		expect(isPaletteShortcut(key({ ctrlKey: true }), false)).toBe(false);
	});
});

describe("isNewChatShortcut", () => {
	it("matches Ctrl+N, or Cmd+N on macOS, and nothing else", () => {
		expect(isNewChatShortcut(key({ key: "n", ctrlKey: true }), false)).toBe(true);
		expect(isNewChatShortcut(key({ key: "N", metaKey: true }), true)).toBe(true);
		expect(isNewChatShortcut(key({ key: "n", ctrlKey: true, shiftKey: true }), false)).toBe(false);
		expect(isNewChatShortcut(key({ key: "n", ctrlKey: true, altKey: true }), false)).toBe(false);
		expect(newChatShortcutLabel(false)).toBe("Ctrl+N");
		expect(newChatShortcutLabel(true)).toBe("⌘N");
	});
});

describe("shortcutLabel", () => {
	it("names the keys for each platform", () => {
		expect(shortcutLabel("sidebar", false)).toBe("Ctrl+B");
		expect(shortcutLabel("details", false)).toBe("Ctrl+Shift+B");
		expect(shortcutLabel("sidebar", true)).toBe("⌘B");
		expect(shortcutLabel("details", true)).toBe("⇧⌘B");
	});
});

describe("settings shortcut", () => {
	const comma = (over: Partial<KeyboardEvent>) => ({ key: ",", ctrlKey: false, metaKey: false, shiftKey: false, altKey: false, isComposing: false, ...over });
	it("opens on Ctrl+, off macOS and Cmd+, on it", () => {
		expect(isSettingsShortcut(comma({ ctrlKey: true }), false)).toBe(true);
		expect(isSettingsShortcut(comma({ metaKey: true }), false)).toBe(false);
		expect(isSettingsShortcut(comma({ metaKey: true }), true)).toBe(true);
		expect(isSettingsShortcut(comma({ ctrlKey: true, shiftKey: true }), false)).toBe(false);
		expect(isSettingsShortcut(comma({ key: "." , ctrlKey: true }), false)).toBe(false);
		expect(settingsShortcutLabel(true)).toBe("⌘,");
		expect(settingsShortcutLabel(false)).toBe("Ctrl+,");
	});
});
