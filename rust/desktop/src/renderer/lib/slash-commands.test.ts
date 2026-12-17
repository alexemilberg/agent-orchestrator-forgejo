import { describe, expect, it } from "vitest";
import type { ConversationSkill } from "../../shared/bridge";
import { applyCommand, canonicalCommand, enterPicks, matchCommands, slashQuery } from "./slash-commands";

const command = (name: string, description = ""): ConversationSkill => ({ name, displayName: name, description, source: "agent" });

describe("slashQuery", () => {
	it("is what follows a leading slash, up to the caret", () => {
		expect(slashQuery("/", 1)).toBe("");
		expect(slashQuery("/com", 4)).toBe("com");
		expect(slashQuery("/compact", 3)).toBe("co");
	});

	it("is null once the caret leaves the first word", () => {
		expect(slashQuery("/compact now", 12)).toBeNull();
		expect(slashQuery("/compact ", 9)).toBeNull();
		expect(slashQuery("/compact\n", 9)).toBeNull();
	});

	it("is null without a slash at the very start", () => {
		expect(slashQuery("", 0)).toBeNull();
		expect(slashQuery(" /compact", 9)).toBeNull();
		expect(slashQuery("run /compact", 12)).toBeNull();
		expect(slashQuery("/compact", 0)).toBeNull();
	});

	it("is null for a path", () => {
		expect(slashQuery("/usr/bin", 8)).toBeNull();
	});
});

describe("matchCommands", () => {
	const commands = [command("review", "Review the branch"), command("compact", "Clear history but keep a summary"), command("pr-comments", "Get comments"), command("mcp:fetch", "")];

	it("lists everything, in the agent's order, for an empty query", () => {
		expect(matchCommands(commands, "").map((c) => c.name)).toEqual(["review", "compact", "pr-comments", "mcp:fetch"]);
	});

	it("ranks name prefixes, then names, then descriptions", () => {
		expect(matchCommands(commands, "c").map((c) => c.name)).toEqual(["compact", "pr-comments", "mcp:fetch", "review"]);
		expect(matchCommands(commands, "SUMMARY").map((c) => c.name)).toEqual(["compact"]);
		expect(matchCommands(commands, "zzz")).toEqual([]);
	});

	it("puts a name typed in full first, so Enter sends it", () => {
		const listed = [command("review-pr"), command("review")];
		const ranked = matchCommands(listed, "Review");
		expect(ranked.map((c) => c.name)).toEqual(["review", "review-pr"]);
		expect(enterPicks("Review", ranked[0].name)).toBe(false);
	});

	it("keeps every match, however many", () => {
		const many = Array.from({ length: 80 }, (_, i) => command(`c${i}`));
		expect(matchCommands(many, "")).toHaveLength(80);
		expect(matchCommands(many, "c")).toHaveLength(80);
	});
});

describe("enterPicks", () => {
	it("completes a name that contains what was typed", () => {
		expect(enterPicks("", "compact")).toBe(true);
		expect(enterPicks("co", "compact")).toBe(true);
		expect(enterPicks("COMP", "compact")).toBe(true);
		expect(enterPicks("fetch", "mcp:fetch")).toBe(true);
	});

	it("sends a command typed in full", () => {
		expect(enterPicks("review", "review")).toBe(false);
		expect(enterPicks("Review", "review")).toBe(false);
	});

	it("does not swap in a command matched by its description", () => {
		expect(enterPicks("summary", "compact")).toBe(false);
	});
});

describe("canonicalCommand", () => {
	const commands = [command("review"), command("mcp:Fetch")];

	it("spells a command as the agent lists it", () => {
		expect(canonicalCommand("/Review the tests", commands)).toBe("/review the tests");
		expect(canonicalCommand("/REVIEW", commands)).toBe("/review");
		expect(canonicalCommand("/mcp:fetch url", commands)).toBe("/mcp:Fetch url");
	});

	it("leaves anything else alone", () => {
		expect(canonicalCommand("/review the tests", commands)).toBe("/review the tests");
		expect(canonicalCommand("/reviewer", commands)).toBe("/reviewer");
		expect(canonicalCommand("Review /Review", commands)).toBe("Review /Review");
		expect(canonicalCommand("/Review", [])).toBe("/Review");
	});

	it("keeps an exact name when another differs only in case", () => {
		const both = [command("review"), command("Review")];
		expect(canonicalCommand("/Review fix tests", both)).toBe("/Review fix tests");
		expect(canonicalCommand("/REVIEW", both)).toBe("/review");
	});
});

describe("applyCommand", () => {
	it("replaces the first word and puts the caret after the space", () => {
		expect(applyCommand("/com", "compact")).toEqual({ text: "/compact ", caret: 9 });
		expect(applyCommand("/", "review")).toEqual({ text: "/review ", caret: 8 });
	});

	it("keeps what follows", () => {
		expect(applyCommand("/co keep the tests", "compact")).toEqual({ text: "/compact keep the tests", caret: 9 });
		expect(applyCommand("/co\nsecond line", "compact")).toEqual({ text: "/compact \nsecond line", caret: 9 });
	});
});
