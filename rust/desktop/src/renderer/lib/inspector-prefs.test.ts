import { describe, expect, it } from "vitest";
import {
	INSPECTOR_DEFAULT_WIDTH,
	INSPECTOR_MAX_WIDTH,
	INSPECTOR_MIN_WIDTH,
	INSPECTOR_PREFS_KEY,
	defaultSections,
	loadInspectorPrefs,
	parseInspectorPrefs,
	railView,
	saveInspectorPrefs,
	serializeInspectorPrefs,
	sessionRail,
	withSectionToggled,
	withSessionOpen,
	withWidth,
} from "./inspector-prefs";

function memory(initial: string | null = null): Pick<Storage, "getItem" | "setItem"> {
	let value = initial;
	return {
		getItem: () => value,
		setItem: (_key, next) => {
			value = next;
		},
	};
}

describe("parseInspectorPrefs", () => {
	it("starts open, at the default width, with every section open", () => {
		const prefs = parseInspectorPrefs(null);
		expect(prefs).toEqual({ width: INSPECTOR_DEFAULT_WIDTH, defaultOpen: true, sessions: {} });
		expect(sessionRail(prefs, "chat-a")).toEqual({ open: true, sections: defaultSections() });
	});

	it("keeps a shared width and uses the old single open flag as the default for a chat with no record", () => {
		const prefs = parseInspectorPrefs(JSON.stringify({ open: false, width: 360 }));
		expect(prefs.width).toBe(360);
		expect(sessionRail(prefs, "chat-a").open).toBe(false);
		expect(sessionRail(prefs, "chat-b").open).toBe(false);
		expect(sessionRail(prefs, "chat-a").sections).toEqual(defaultSections());
	});

	it("clamps the width and ignores a file it cannot read", () => {
		expect(parseInspectorPrefs(JSON.stringify({ width: 10 })).width).toBe(INSPECTOR_MIN_WIDTH);
		expect(parseInspectorPrefs(JSON.stringify({ width: 9000 })).width).toBe(INSPECTOR_MAX_WIDTH);
		expect(parseInspectorPrefs(JSON.stringify({ width: Number.NaN }))).toEqual(parseInspectorPrefs(null));
		expect(parseInspectorPrefs("nope")).toEqual(parseInspectorPrefs(null));
		expect(parseInspectorPrefs("[]")).toEqual(parseInspectorPrefs(null));
	});

	it("reads each chat's open flag and collapsed sections, and drops junk", () => {
		const prefs = parseInspectorPrefs(
			JSON.stringify({
				width: 300,
				open: false,
				sessions: {
					"": { open: true },
					broken: "no",
					"chat-a": { open: true, sections: { plan: false, files: "x", unknown: false } },
					"chat-b": { sections: { workspace: false } },
				},
			}),
		);
		expect(sessionRail(prefs, "chat-a")).toEqual({ open: true, sections: { ...defaultSections(), plan: false } });
		// A record with no open flag keeps the old shared default.
		expect(sessionRail(prefs, "chat-b").open).toBe(false);
		expect(sessionRail(prefs, "chat-b").sections.workspace).toBe(false);
		expect(sessionRail(prefs, "chat-b").sections.status).toBe(true);
		expect(prefs.sessions.broken).toBeUndefined();
		expect(prefs.sessions[""]).toBeUndefined();
	});
});

describe("per-chat rail changes", () => {
	it("opens one chat without opening the others", () => {
		const prefs = parseInspectorPrefs(JSON.stringify({ open: false, width: 360 }));
		const next = withSessionOpen(prefs, "chat-a", true);
		expect(sessionRail(next, "chat-a").open).toBe(true);
		expect(sessionRail(next, "chat-b").open).toBe(false);
		expect(next.width).toBe(360);
		expect(withSessionOpen(next, "chat-a", true)).toBe(next);
	});

	it("forgets a chat that is put back to the default with every section open", () => {
		const closed = withSessionOpen(parseInspectorPrefs(null), "chat-a", false);
		expect(closed.sessions["chat-a"]?.open).toBe(false);
		const reopened = withSessionOpen(closed, "chat-a", true);
		expect(reopened.sessions["chat-a"]).toBeUndefined();
		expect(sessionRail(reopened, "chat-a").open).toBe(true);
	});

	it("collapses and expands a section on one chat only", () => {
		let prefs = parseInspectorPrefs(JSON.stringify({ open: false, width: 320 }));
		prefs = withSectionToggled(prefs, "chat-a", "files");
		prefs = withSectionToggled(prefs, "chat-a", "activity");
		expect(sessionRail(prefs, "chat-a")).toEqual({
			open: false,
			sections: { ...defaultSections(), files: false, activity: false },
		});
		expect(sessionRail(prefs, "chat-b").sections).toEqual(defaultSections());

		prefs = withSectionToggled(prefs, "chat-a", "files");
		expect(sessionRail(prefs, "chat-a").sections.files).toBe(true);
		expect(sessionRail(prefs, "chat-a").sections.activity).toBe(false);
		// Opening the rail does not expand what this chat collapsed.
		prefs = withSessionOpen(prefs, "chat-a", true);
		expect(sessionRail(prefs, "chat-a").open).toBe(true);
		expect(sessionRail(prefs, "chat-a").sections.activity).toBe(false);
		expect(sessionRail(prefs, "chat-b").open).toBe(false);
	});

	it("ignores a toggle that names no chat", () => {
		const prefs = parseInspectorPrefs(null);
		expect(withSectionToggled(prefs, "", "status")).toBe(prefs);
		expect(withSessionOpen(prefs, "", false)).toBe(prefs);
	});

	it("changes the shared width without touching chat records", () => {
		const prefs = withSectionToggled(parseInspectorPrefs(null), "chat-a", "plan");
		const wider = withWidth(prefs, 400.4);
		expect(wider.width).toBe(400);
		expect(wider.sessions).toBe(prefs.sessions);
		expect(withWidth(wider, 400)).toBe(wider);
		expect(withWidth(wider, 10).width).toBe(INSPECTOR_MIN_WIDTH);
	});

	it("round-trips through storage", () => {
		let prefs = withWidth(parseInspectorPrefs(JSON.stringify({ open: false, width: 280 })), 410);
		prefs = withSessionOpen(prefs, "chat-a", true);
		prefs = withSectionToggled(prefs, "chat-a", "workspace");
		prefs = withSectionToggled(prefs, "chat-b", "status");
		const store = memory();
		saveInspectorPrefs(store, prefs);
		expect(store.getItem(INSPECTOR_PREFS_KEY)).toBe(serializeInspectorPrefs(prefs));
		const loaded = loadInspectorPrefs(store);
		expect(loaded.defaultOpen).toBe(false);
		expect(railView(loaded, "chat-a")).toEqual({ width: 410, open: true, sections: { ...defaultSections(), workspace: false } });
		expect(railView(loaded, "chat-b")).toEqual({ width: 410, open: false, sections: { ...defaultSections(), status: false } });
		expect(railView(loaded, "chat-c")).toEqual({ width: 410, open: false, sections: defaultSections() });
	});

	it("keeps working when storage cannot be read or written", () => {
		const broken = {
			getItem: () => {
				throw new Error("blocked");
			},
			setItem: () => {
				throw new Error("blocked");
			},
		};
		expect(loadInspectorPrefs(broken)).toEqual(parseInspectorPrefs(null));
		expect(() => saveInspectorPrefs(broken, parseInspectorPrefs(null))).not.toThrow();
		expect(loadInspectorPrefs(null)).toEqual(parseInspectorPrefs(null));
	});
});
