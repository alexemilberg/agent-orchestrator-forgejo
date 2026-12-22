import { describe, expect, it } from "vitest";
import { parseNotificationSettings } from "./notifications";

describe("parseNotificationSettings", () => {
	it("notifies about everything by default", () => {
		for (const raw of [null, undefined, "x", {}, { needsInput: "no" }]) expect(parseNotificationSettings(raw)).toEqual({ needsInput: true, finished: true });
	});

	it("changes only what is given", () => {
		expect(parseNotificationSettings({ finished: false }, { needsInput: false, finished: true })).toEqual({ needsInput: false, finished: false });
	});

	it("keeps each choice made", () => {
		expect(parseNotificationSettings({ finished: false, other: 1 })).toEqual({ needsInput: true, finished: false });
	});
});
