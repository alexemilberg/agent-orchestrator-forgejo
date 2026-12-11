import { describe, expect, it } from "vitest";
import { readThemeSettings, resolveMode, THEME_MODE_KEY, THEME_STYLE_KEY, windowTheme } from "./theme";

const store = (values: Record<string, string>) => ({ getItem: (key: string) => values[key] ?? null });

describe("theme settings", () => {
	it("defaults to the system mode and Orchestrate", () => {
		expect(readThemeSettings(store({}))).toEqual({ mode: "system", style: "orchestrate" });
		expect(readThemeSettings(null)).toEqual({ mode: "system", style: "orchestrate" });
	});

	it("reads a stored mode and theme", () => {
		expect(readThemeSettings(store({ [THEME_MODE_KEY]: "light", [THEME_STYLE_KEY]: "gruvbox" }))).toEqual({ mode: "light", style: "gruvbox" });
	});

	it("ignores values it does not know", () => {
		expect(readThemeSettings(store({ [THEME_MODE_KEY]: "sepia", [THEME_STYLE_KEY]: "not-a-theme" }))).toEqual({ mode: "system", style: "orchestrate" });
	});

	it("resolves the system mode", () => {
		expect(resolveMode("system", () => "light")).toBe("light");
		expect(resolveMode("dark", () => "light")).toBe("dark");
	});

	it("paints the window with the theme's canvas in the resolved mode", () => {
		expect(windowTheme({ mode: "system", style: "catppuccin" }, "dark")).toEqual({ mode: "system", background: "#1e1e2e" });
		expect(windowTheme({ mode: "light", style: "claude" }, "light")).toEqual({ mode: "light", background: "#faf9f5" });
	});
});
