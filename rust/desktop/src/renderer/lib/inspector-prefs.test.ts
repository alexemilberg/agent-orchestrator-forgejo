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
	withTab,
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

const UPGRADE = Date.parse("2026-12-19T12:00:00Z");
const chatA = { id: "chat-a" };
const chatB = { id: "chat-b" };
const chatC = { id: "chat-c" };
/** Created before the upgrade. */
const oldChat = { id: "old", createdAt: "2026-12-01T00:00:00Z" };
/** Created after the upgrade. */
const newChat = { id: "new", createdAt: "2026-12-20T00:00:00Z" };

describe("parseInspectorPrefs", () => {
	it("starts closed, at the default width, with every section open", () => {
		const prefs = parseInspectorPrefs(null);
		expect(prefs).toEqual({ width: INSPECTOR_DEFAULT_WIDTH, sessions: {} });
		expect(sessionRail(prefs, chatA)).toEqual({ open: false, tab: "overview", sections: defaultSections() });
		expect(sessionRail(prefs, newChat).open).toBe(false);
	});

	it("clamps the width and ignores a file it cannot read", () => {
		expect(parseInspectorPrefs(JSON.stringify({ width: 10 })).width).toBe(INSPECTOR_MIN_WIDTH);
		expect(parseInspectorPrefs(JSON.stringify({ width: 9000 })).width).toBe(INSPECTOR_MAX_WIDTH);
		expect(parseInspectorPrefs(JSON.stringify({ width: Number.NaN }))).toEqual(parseInspectorPrefs(null));
		expect(parseInspectorPrefs("nope")).toEqual(parseInspectorPrefs(null));
		expect(parseInspectorPrefs("[]")).toEqual(parseInspectorPrefs(null));
	});

	it("reads each chat's open flag and collapsed sections, and drops junk and records that match the default", () => {
		const prefs = parseInspectorPrefs(
			JSON.stringify({
				width: 300,
				sessions: {
					"": { open: true },
					broken: "no",
					idle: { open: false },
					"chat-a": { open: true, sections: { plan: false, files: "x", unknown: false } },
					"chat-b": { sections: { workspace: false } },
				},
			}),
		);
		expect(sessionRail(prefs, chatA)).toEqual({ open: true, tab: "overview", sections: { ...defaultSections(), plan: false } });
		// A record with no open flag is closed.
		expect(sessionRail(prefs, chatB).open).toBe(false);
		expect(sessionRail(prefs, chatB).sections.workspace).toBe(false);
		expect(sessionRail(prefs, chatB).sections.status).toBe(true);
		expect(prefs.sessions.broken).toBeUndefined();
		expect(prefs.sessions[""]).toBeUndefined();
		expect(prefs.sessions.idle).toBeUndefined();
	});
});

describe("upgrading from the shared open flag", () => {
	it("keeps chats from before the upgrade open when the old flag was open, and starts new chats closed", () => {
		const prefs = parseInspectorPrefs(JSON.stringify({ open: true, width: 360 }), UPGRADE);
		expect(prefs.width).toBe(360);
		expect(prefs.openBefore).toBe(UPGRADE);
		expect(sessionRail(prefs, oldChat)).toEqual({ open: true, tab: "overview", sections: defaultSections() });
		expect(sessionRail(prefs, newChat).open).toBe(false);
		expect(sessionRail(prefs, chatA).open).toBe(false);
	});

	it("keeps an old chat that was closed under the open flag closed, and reads a legacy record with no open flag as open", () => {
		const prefs = parseInspectorPrefs(
			JSON.stringify({
				open: true,
				width: 300,
				sessions: { old: { open: false }, legacy: { sections: { plan: false } } },
			}),
			UPGRADE,
		);
		expect(sessionRail(prefs, oldChat).open).toBe(false);
		expect(sessionRail(prefs, { id: "legacy" })).toEqual({ open: true, tab: "overview", sections: { ...defaultSections(), plan: false } });
	});

	it("needs no stamp when the old flag was closed", () => {
		const prefs = parseInspectorPrefs(JSON.stringify({ open: false, width: 360, sessions: { old: { open: false } } }), UPGRADE);
		expect(prefs.openBefore).toBeUndefined();
		expect(prefs.sessions).toEqual({});
		expect(sessionRail(prefs, oldChat).open).toBe(false);
	});

	it("stamps the upgrade once, on the first load, and keeps it", () => {
		const store = memory(JSON.stringify({ open: true, width: 360 }));
		loadInspectorPrefs(store, UPGRADE);
		expect(JSON.parse(store.getItem(INSPECTOR_PREFS_KEY) ?? "")).toEqual({ width: 360, openBefore: UPGRADE });
		const later = loadInspectorPrefs(store, UPGRADE + 1_000_000);
		expect(later.openBefore).toBe(UPGRADE);
		expect(sessionRail(later, oldChat).open).toBe(true);
	});

	it("forgets an old chat put back to open, its default", () => {
		const prefs = parseInspectorPrefs(JSON.stringify({ open: true, width: 300 }), UPGRADE);
		const closed = withSessionOpen(prefs, oldChat, false);
		expect(closed.sessions.old?.open).toBe(false);
		const reopened = withSessionOpen(closed, oldChat, true);
		expect(reopened.sessions.old).toBeUndefined();
	});
});

describe("per-chat rail changes", () => {
	it("opens one chat without opening the others", () => {
		const prefs = parseInspectorPrefs(JSON.stringify({ width: 360 }));
		const next = withSessionOpen(prefs, chatA, true);
		expect(sessionRail(next, chatA).open).toBe(true);
		expect(sessionRail(next, chatB).open).toBe(false);
		expect(next.width).toBe(360);
		expect(withSessionOpen(next, chatA, true)).toBe(next);
	});

	it("forgets a chat that is put back to the default, closed with every section open", () => {
		const opened = withSessionOpen(parseInspectorPrefs(null), chatA, true);
		expect(opened.sessions["chat-a"]?.open).toBe(true);
		const closed = withSessionOpen(opened, chatA, false);
		expect(closed.sessions["chat-a"]).toBeUndefined();
		expect(sessionRail(closed, chatA).open).toBe(false);
	});

	it("collapses and expands a section on one chat only", () => {
		let prefs = parseInspectorPrefs(JSON.stringify({ width: 320 }));
		prefs = withSectionToggled(prefs, chatA, "files");
		prefs = withSectionToggled(prefs, chatA, "activity");
		expect(sessionRail(prefs, chatA)).toEqual({
			open: false,
			tab: "overview",
			sections: { ...defaultSections(), files: false, activity: false },
		});
		expect(sessionRail(prefs, chatB).sections).toEqual(defaultSections());

		prefs = withSectionToggled(prefs, chatA, "files");
		expect(sessionRail(prefs, chatA).sections.files).toBe(true);
		expect(sessionRail(prefs, chatA).sections.activity).toBe(false);
		// Opening the rail does not expand what this chat collapsed.
		prefs = withSessionOpen(prefs, chatA, true);
		expect(sessionRail(prefs, chatA).open).toBe(true);
		expect(sessionRail(prefs, chatA).sections.activity).toBe(false);
		expect(sessionRail(prefs, chatB).open).toBe(false);
	});

	it("ignores a toggle that names no chat", () => {
		const prefs = parseInspectorPrefs(null);
		expect(withSectionToggled(prefs, { id: "" }, "status")).toBe(prefs);
		expect(withSessionOpen(prefs, { id: "" }, true)).toBe(prefs);
	});

	it("changes the shared width without touching chat records", () => {
		const prefs = withSectionToggled(parseInspectorPrefs(null), chatA, "plan");
		const wider = withWidth(prefs, 400.4);
		expect(wider.width).toBe(400);
		expect(wider.sessions).toBe(prefs.sessions);
		expect(withWidth(wider, 400)).toBe(wider);
		expect(withWidth(wider, 10).width).toBe(INSPECTOR_MIN_WIDTH);
	});

	it("round-trips through storage", () => {
		let prefs = withWidth(parseInspectorPrefs(JSON.stringify({ width: 280 })), 410);
		prefs = withSessionOpen(prefs, chatA, true);
		prefs = withSectionToggled(prefs, chatA, "workspace");
		prefs = withSectionToggled(prefs, chatB, "status");
		const store = memory();
		saveInspectorPrefs(store, prefs);
		expect(store.getItem(INSPECTOR_PREFS_KEY)).toBe(serializeInspectorPrefs(prefs));
		const loaded = loadInspectorPrefs(store);
		expect(railView(loaded, chatA)).toEqual({ width: 410, open: true, tab: "overview", sections: { ...defaultSections(), workspace: false } });
		expect(railView(loaded, chatB)).toEqual({ width: 410, open: false, tab: "overview", sections: { ...defaultSections(), status: false } });
		expect(railView(loaded, chatC)).toEqual({ width: 410, open: false, tab: "overview", sections: defaultSections() });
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

	it("remembers each chat's view, even while the rail is closed", () => {
		const prefs = withTab(parseInspectorPrefs(null), chatA, "changes");
		const loaded = parseInspectorPrefs(serializeInspectorPrefs(prefs));
		expect(sessionRail(loaded, chatA)).toMatchObject({ open: false, tab: "changes" });
		expect(sessionRail(loaded, chatB).tab).toBe("overview");
		expect(withTab(loaded, chatA, "changes")).toBe(loaded);
		expect(withTab(loaded, chatA, "overview").sessions).toEqual({});
		expect(sessionRail(parseInspectorPrefs(JSON.stringify({ sessions: { "chat-a": { open: true, tab: "nope" } } })), chatA).tab).toBe("overview");
	});
});
