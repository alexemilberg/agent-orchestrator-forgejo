import { describe, expect, it } from "vitest";
import {
	FALLBACK_PERMISSION_MODES,
	HARNESSES,
	contextReading,
	formatTokens,
	modelLabel,
	permissionChange,
	permissionKey,
	permissionLabel,
	selectedPermissionKey,
	startSettings,
} from "./composer-settings";

describe("harnesses", () => {
	it("offers only Claude Code so far", () => {
		expect(HARNESSES.filter((h) => h.available).map((h) => h.id)).toEqual(["claude-code"]);
	});
});

describe("permission choices", () => {
	it("labels them in sentence case and names the default by what it does", () => {
		expect(FALLBACK_PERMISSION_MODES.map(permissionLabel)).toEqual(["Ask for approval", "Accept edits", "Plan mode", "Bypass permissions"]);
		expect(permissionLabel({ approvalMode: "auto", planMode: false, name: "" })).toBe("auto");
	});

	it("matches the chat's settings to one choice", () => {
		expect(FALLBACK_PERMISSION_MODES.map(permissionKey)).toEqual(["default", "accept-edits", "plan", "bypass-permissions"]);
		expect(selectedPermissionKey({})).toBe("default");
		expect(selectedPermissionKey({ approvalMode: "accept-edits" })).toBe("accept-edits");
		expect(selectedPermissionKey({ approvalMode: "default", planMode: true })).toBe("plan");
	});

	it("sends both fields, so picking a mode leaves plan mode", () => {
		expect(permissionChange(FALLBACK_PERMISSION_MODES[1])).toEqual({ approvalMode: "accept-edits", planMode: false });
		expect(permissionChange(FALLBACK_PERMISSION_MODES[2])).toEqual({ approvalMode: "default", planMode: true });
	});
});

describe("models", () => {
	const models = [
		{ id: "default", displayName: "Default (recommended)", default: true },
		{ id: "opus", displayName: "Opus", default: false },
	];

	it("labels the selected model", () => {
		expect(modelLabel(models, "opus")).toBe("Opus");
		expect(modelLabel(models, undefined)).toBe("Default (recommended)");
		expect(modelLabel(models, "sonnet[1m]")).toBe("sonnet[1m]");
		expect(modelLabel([], undefined)).toBe("Default model");
	});

	it("starts a chat with the spawn request's names", () => {
		expect(startSettings({})).toEqual({});
		expect(startSettings({ model: "opus", approvalMode: "accept-edits", planMode: false })).toEqual({ model: "opus", permissionMode: "accept-edits" });
		expect(startSettings({ approvalMode: "default", planMode: true })).toEqual({ permissionMode: "default", planMode: true });
	});
});

describe("context reading", () => {
	it("is nothing until the window is known", () => {
		expect(contextReading(null)).toBeNull();
		expect(contextReading(undefined)).toBeNull();
		expect(contextReading({ contextUsed: 500, contextWindow: 0 })).toBeNull();
	});

	it("changes colour at 70% and 90%, clamped to full", () => {
		expect(contextReading({ contextUsed: 52_000, contextWindow: 200_000 })).toEqual({ fraction: 0.26, percent: 26, severity: "normal" });
		expect(contextReading({ contextUsed: 140_000, contextWindow: 200_000 })?.severity).toBe("warn");
		expect(contextReading({ contextUsed: 180_000, contextWindow: 200_000 })?.severity).toBe("critical");
		expect(contextReading({ contextUsed: 210_000, contextWindow: 200_000 })).toEqual({ fraction: 1, percent: 100, severity: "critical" });
	});

	it("formats token counts for a glance", () => {
		expect([0, 950, 1000, 1250, 12_400, 200_000, 1_000_000, 1_250_000, 12_000_000].map(formatTokens)).toEqual([
			"0",
			"950",
			"1k",
			"1.3k",
			"12k",
			"200k",
			"1M",
			"1.3M",
			"12M",
		]);
	});
});
