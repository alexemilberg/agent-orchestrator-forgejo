import { describe, expect, it } from "vitest";
import { parseNotificationSettings } from "./notifications";

describe("parseNotificationSettings", () => {
	it("notifies about everything by default", () => {
		for (const raw of [null, undefined, "x", {}, { needsInput: "no" }]) expect(parseNotificationSettings(raw)).toEqual({ needsInput: true, finished: true });
	});

	it("keeps each choice made", () => {
		expect(parseNotificationSettings({ finished: false, other: 1 })).toEqual({ needsInput: true, finished: false });
	});
});
