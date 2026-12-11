import { describe, expect, it } from "vitest";
import { validateWindowTheme } from "./window-theme";

describe("validateWindowTheme", () => {
	it("accepts a mode and a hex background", () => {
		expect(validateWindowTheme({ mode: "dark", background: "#1E1E2E" })).toEqual({ mode: "dark", background: "#1e1e2e" });
	});

	it.each([null, "dark", {}, { mode: "sepia", background: "#000000" }, { mode: "light", background: "red" }, { mode: "light", background: "#fff" }])(
		"refuses %j",
		(raw) => {
			expect(validateWindowTheme(raw)).toBeNull();
		},
	);
});
