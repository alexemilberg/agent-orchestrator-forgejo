import { afterEach, describe, expect, it, vi } from "vitest";
import type { PermissionModeChoice } from "../../shared/bridge";
import { BUILT_IN_DEFAULTS, CHAT_DEFAULTS_KEY, fitDefaults, parseChatDefaults, readChatDefaults, setChatDefaults } from "./chat-defaults";
import { FALLBACK_PERMISSION_MODES } from "./composer-settings";

const GROK: PermissionModeChoice[] = [
	{ approvalMode: "default", planMode: false, name: "Manual" },
	{ approvalMode: "auto", planMode: false, name: "Auto" },
	{ approvalMode: "bypass-permissions", planMode: false, name: "Bypass" },
];

describe("parseChatDefaults", () => {
	it("asks for approval, out of plan mode, when nothing is stored", () => {
		expect(parseChatDefaults(null)).toEqual(BUILT_IN_DEFAULTS);
		expect(parseChatDefaults("not json")).toEqual(BUILT_IN_DEFAULTS);
		expect(parseChatDefaults("[]")).toEqual(BUILT_IN_DEFAULTS);
	});

	it("keeps a known approval mode and the plan switch", () => {
		expect(parseChatDefaults(JSON.stringify({ approvalMode: "accept-edits", planMode: true }))).toEqual({ approvalMode: "accept-edits", planMode: true });
	});

	it("drops an approval mode it does not know", () => {
		expect(parseChatDefaults(JSON.stringify({ approvalMode: "dontAsk", planMode: "yes" }))).toEqual(BUILT_IN_DEFAULTS);
	});

	it("reads from storage, and survives storage that throws", () => {
		const stored = JSON.stringify({ approvalMode: "auto", planMode: false });
		expect(readChatDefaults({ getItem: (key) => (key === CHAT_DEFAULTS_KEY ? stored : null) })).toEqual({ approvalMode: "auto", planMode: false });
		expect(
			readChatDefaults({
				getItem: () => {
					throw new Error("denied");
				},
			}),
		).toEqual(BUILT_IN_DEFAULTS);
	});
});

describe("fitDefaults", () => {
	it("applies nothing until the agent's catalog has loaded", () => {
		expect(fitDefaults({ approvalMode: "accept-edits", planMode: true }, null)).toEqual({});
		expect(fitDefaults({ approvalMode: "accept-edits", planMode: true }, undefined)).toEqual({});
	});

	it("fits to the picker's fallback when the agent reports no modes", () => {
		expect(fitDefaults({ approvalMode: "accept-edits", planMode: true }, [])).toEqual({ approvalMode: "accept-edits", planMode: true });
		expect(fitDefaults({ approvalMode: "auto", planMode: false }, [])).toEqual({});
	});

	it("leaves the agent's default alone", () => {
		expect(fitDefaults(BUILT_IN_DEFAULTS, FALLBACK_PERMISSION_MODES)).toEqual({});
	});

	it("applies what the agent offers", () => {
		expect(fitDefaults({ approvalMode: "accept-edits", planMode: true }, FALLBACK_PERMISSION_MODES)).toEqual({ approvalMode: "accept-edits", planMode: true });
		expect(fitDefaults({ approvalMode: "auto", planMode: false }, GROK)).toEqual({ approvalMode: "auto" });
	});

	it("drops what the agent does not offer", () => {
		expect(fitDefaults({ approvalMode: "accept-edits", planMode: true }, GROK)).toEqual({});
		expect(fitDefaults({ approvalMode: "auto", planMode: true }, FALLBACK_PERMISSION_MODES)).toEqual({ planMode: true });
	});
});

describe("setChatDefaults", () => {
	afterEach(() => vi.unstubAllGlobals());

	it("keeps another window's change to the other field", () => {
		const items = new Map<string, string>();
		vi.stubGlobal("window", {
			localStorage: { getItem: (k: string) => items.get(k) ?? null, setItem: (k: string, v: string) => items.set(k, v) },
			addEventListener: () => {},
			removeEventListener: () => {},
		});
		setChatDefaults({ approvalMode: "accept-edits" });
		// Another window turns plan mode on; this one has not heard.
		items.set(CHAT_DEFAULTS_KEY, JSON.stringify({ approvalMode: "accept-edits", planMode: true }));
		setChatDefaults({ approvalMode: "auto" });
		expect(parseChatDefaults(items.get(CHAT_DEFAULTS_KEY) ?? null)).toEqual({ approvalMode: "auto", planMode: true });
	});

	it("builds on a change storage refused, once it saves again", () => {
		const items = new Map<string, string>([[CHAT_DEFAULTS_KEY, JSON.stringify({ approvalMode: "default", planMode: false })]]);
		let full = true;
		vi.stubGlobal("window", {
			localStorage: {
				getItem: (k: string) => items.get(k) ?? null,
				setItem: (k: string, v: string) => {
					if (full) throw new Error("quota");
					items.set(k, v);
				},
			},
			addEventListener: () => {},
			removeEventListener: () => {},
		});
		setChatDefaults({ planMode: true });
		full = false;
		setChatDefaults({ approvalMode: "auto" });
		expect(parseChatDefaults(items.get(CHAT_DEFAULTS_KEY) ?? null)).toEqual({ approvalMode: "auto", planMode: true });
	});
});
