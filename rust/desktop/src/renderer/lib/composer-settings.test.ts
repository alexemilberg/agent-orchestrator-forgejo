import { describe, expect, it } from "vitest";
import {
	FALLBACK_PERMISSION_MODES,
	HARNESSES,
	harnessName,
	approvalChange,
	approvalChoices,
	contextReading,
	defaultResolvesTo,
	formatTokens,
	modelLabel,
	modelRowLabel,
	offersPlan,
	permissionLabel,
	planChange,
	selectedApproval,
	startSettings,
} from "./composer-settings";

describe("harnesses", () => {
	it("offers every agent but Codex so far", () => {
		expect(HARNESSES.filter((h) => h.available).map((h) => h.id)).toEqual(["claude-code", "opencode", "cursor", "grok"]);
	});

	it("names a chat's agent, Claude Code for chats from before harnesses", () => {
		expect(harnessName("opencode")).toBe("OpenCode");
		expect(harnessName("")).toBe("Claude Code");
		expect(harnessName(undefined)).toBe("Claude Code");
		expect(harnessName("someday")).toBe("someday");
	});
});

describe("permission choices", () => {
	it("uses the agent's names, and names the default by what it does", () => {
		expect(FALLBACK_PERMISSION_MODES.map(permissionLabel)).toEqual(["Ask for approval", "Accept Edits", "Plan Mode", "Bypass Permissions"]);
		expect(permissionLabel({ approvalMode: "auto", planMode: false, name: "" })).toBe("auto");
	});

	it("lists approval modes as rows and plan mode as its own switch", () => {
		expect(approvalChoices(FALLBACK_PERMISSION_MODES).map((c) => c.approvalMode)).toEqual(["default", "accept-edits", "bypass-permissions"]);
		expect(offersPlan(FALLBACK_PERMISSION_MODES)).toBe(true);
		expect(offersPlan(approvalChoices(FALLBACK_PERMISSION_MODES))).toBe(false);
	});

	it("picks an approval mode out of plan mode, and switches plan on its current mode", () => {
		expect(selectedApproval({})).toBe("default");
		expect(selectedApproval({ approvalMode: "accept-edits", planMode: true })).toBe("accept-edits");
		expect(approvalChange("accept-edits")).toEqual({ approvalMode: "accept-edits", planMode: false });
		expect(planChange({ approvalMode: "accept-edits" }, true)).toEqual({ approvalMode: "accept-edits", planMode: true });
		expect(planChange({}, false)).toEqual({ approvalMode: "default", planMode: false });
	});
});

describe("models", () => {
	const models = [
		{ id: "default", displayName: "Default (recommended)", description: "Opus 5.5 · Best for everyday, complex tasks", default: true },
		{ id: "opus", displayName: "Opus 5.5", default: false },
	];

	it("shows the model the default stands for", () => {
		expect(defaultResolvesTo(models[0])).toBe("Opus 5.5");
		expect(defaultResolvesTo(models[1])).toBeUndefined();
		expect(modelLabel(models, undefined)).toBe("Opus 5.5");
		expect(modelLabel(models, "default")).toBe("Opus 5.5");
		expect(modelLabel(models, "opus")).toBe("Opus 5.5");
		expect(modelLabel(models, "sonnet[1m]")).toBe("sonnet[1m]");
		expect(modelLabel([{ id: "default", displayName: "Default", default: true }], undefined)).toBe("Default");
		expect(modelLabel([], undefined)).toBe("Default model");
		expect(models.map(modelRowLabel)).toEqual(["Default", "Opus 5.5"]);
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
		expect([0, 950, 1000, 1250, 12_400, 200_000, 1_000_000, 1_250_000, 12_000_000].map(formatTokens)).toEqual(["0", "950", "1k", "1.3k", "12k", "200k", "1M", "1.3M", "12M"]);
	});
});
