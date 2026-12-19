import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { THEMES } from "./theme-palettes";
import { buildThemeStylesheet, deriveThemeTokens, ROW_TINT_MIN_CONTRAST, rowTintTokens } from "./theme-tokens";
import { contrastRatio } from "./theme-color";

const tokensCss = readFileSync(resolve(__dirname, "../tokens.css"), "utf8");

describe("theme tokens", () => {
	it.each([
		["#0078d4", "#ffffff"],
		["#4493f8", "#ffffff"],
		["#cba6f7", "#000000"],
		["#ffdf60", "#000000"],
		["#000000", "#ffffff"],
		["#ffffff", "#000000"],
	])("uses the selected lighter label preference on %s", (fill, label) => {
		for (const mode of ["dark", "light"] as const) {
			const tokens = deriveThemeTokens({ ...THEMES[0][mode], primary: fill, accent: fill }, mode);
			expect(tokens["--primary-foreground"]).toBe(label);
			expect(tokens["--color-brand-logo-foreground"]).toBe(label);
		}
	});

	it("only derives tokens that tokens.css defines", () => {
		const unknown = Object.keys(deriveThemeTokens(THEMES[1].dark, "dark")).filter(
			(name) => !tokensCss.includes(`${name}:`),
		);
		expect(unknown).toEqual([]);
	});

	it("emits a dark and a light block for every named theme, never for Orchestrate", () => {
		const css = buildThemeStylesheet();
		for (const theme of THEMES.slice(1)) {
			expect(css).toContain(`:root[data-style-theme="${theme.id}"] {`);
			expect(css).toContain(`:root[data-style-theme="${theme.id}"][data-theme="light"] {`);
		}
		expect(css).not.toContain('"orchestrate"');
	});

	it("keeps the Validating lane off the yellow that In review already uses", () => {
		for (const theme of THEMES.slice(1)) {
			for (const mode of ["dark", "light"] as const) {
				const tokens = deriveThemeTokens(theme[mode], mode);
				const validating = tokens["--color-status-validating"];
				expect(validating, `${theme.id}/${mode}`).not.toBe(theme[mode].yellow);
				expect(validating, `${theme.id}/${mode}`).not.toBe(tokens["--color-status-in-review"]);
				expect(validating, `${theme.id}/${mode}`).not.toBe(tokens["--color-status-working"]);
				expect(validating, `${theme.id}/${mode}`).not.toBe(tokens["--color-status-ready"]);
			}
		}
	});

	it("gives every theme's sidebar row tints text that clears AA, at rest and under the pointer", () => {
		for (const theme of THEMES) {
			for (const mode of ["dark", "light"] as const) {
				const tokens = rowTintTokens(theme[mode]);
				for (const name of ["working", "asking", "ready", "failed"]) {
					const text = tokens[`--row-tint-${name}-foreground`];
					for (const fill of [tokens[`--row-tint-${name}`], tokens[`--row-tint-${name}-hover`]]) {
						expect(contrastRatio(text, fill), `${theme.id}/${mode}/${name}`).toBeGreaterThanOrEqual(ROW_TINT_MIN_CONTRAST);
					}
				}
			}
		}
	});

	it("writes Orchestrate's row tints into tokens.css as rowTintTokens derives them", () => {
		const [dark, light] = [tokensCss.indexOf(":root,"), tokensCss.indexOf(':root[data-theme="light"] {')];
		const blocks = { dark: tokensCss.slice(dark, light), light: tokensCss.slice(light) };
		for (const mode of ["dark", "light"] as const) {
			for (const [name, value] of Object.entries(rowTintTokens(THEMES[0][mode]))) {
				expect(blocks[mode], `${mode} ${name}`).toContain(`${name}: ${value};`);
			}
		}
	});

	it("resolves every derived value to a concrete hex color for xterm", () => {
		for (const theme of THEMES) {
			for (const mode of ["dark", "light"] as const) {
				for (const value of Object.values(deriveThemeTokens(theme[mode], mode))) {
					expect(value).toMatch(/^#[0-9a-f]{6}([0-9a-f]{2})?$/);
				}
			}
		}
	});
});
