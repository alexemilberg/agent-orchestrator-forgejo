/**
 * Named color themes. Every theme ships a dark and a light palette of a few
 * base roles; theme-tokens.ts derives every color token from them. Values are
 * the theme's canonical colors, nudged only where a role failed the contrast
 * floor in theme-palettes.test.ts. Ported from the old app's
 * packages/shared/theme/palettes.ts.
 *
 * To add a theme, add an entry here: no CSS is needed.
 */

export type ThemePalette = {
	/** Main canvas. */
	bg: string;
	/** Sidebar rail; usually one step darker than `bg` in dark mode. */
	sidebar: string;
	/** Raised cards and grouped content. */
	panel: string;
	/** Hover, selected and input sub-surfaces. */
	element: string;
	text: string;
	/** Secondary text; must stay readable (WCAG AA) on `bg`. */
	muted: string;
	/** Links, focus ring, selection, brand mark. */
	accent: string;
	/** Primary button fill when it differs from `accent`. */
	primary?: string;
	red: string;
	orange: string;
	yellow: string;
	green: string;
	blue: string;
	purple: string;
	cyan: string;
};

export type ThemeDefinition = {
	id: string;
	label: string;
	dark: ThemePalette;
	light: ThemePalette;
};

export const THEMES = [
	{
		// Owned by tokens.css; these values only feed the picker swatch and the
		// native window background.
		id: "orchestrate",
		label: "Orchestrate",
		dark: {
			bg: "#1c1b1a", sidebar: "#151413", panel: "#252423", element: "#2f2e2d",
			text: "#f6f5f4", muted: "#a9a7a6", accent: "#338ad3", primary: "#e0dfde",
			red: "#ff6467", orange: "#f06445", yellow: "#facc15", green: "#4ade80",
			blue: "#60a5fa", purple: "#c084fc", cyan: "#56b6c2",
		},
		light: {
			bg: "#fbfaf9", sidebar: "#f5f4f3", panel: "#ffffff", element: "#f1f0ef",
			text: "#121111", muted: "#5f5d5c", accent: "#338ad3", primary: "#201f1e",
			red: "#e7000b", orange: "#c2412d", yellow: "#ca8a04", green: "#16a34a",
			blue: "#2563eb", purple: "#9333ea", cyan: "#3d7a7a",
		},
	},
	{
		id: "claude",
		label: "Claude",
		// Claude's warm neutrals with Claude Code's terminal hues: clay accent and
		// primary, success/error/permission/auto-accept/plan-mode colours.
		// Light: clay deepened to #c15f3c, and orange/yellow pulled toward amber and
		// olive, so the accent stays apart from the attention states.
		dark: {
			bg: "#262624", sidebar: "#1f1e1d", panel: "#30302e", element: "#3a3936",
			text: "#faf9f5", muted: "#a6a39a", accent: "#d97757",
			red: "#ff6b80", orange: "#e8a04a", yellow: "#ffc107", green: "#4eba65",
			blue: "#b1b9f9", purple: "#af87ff", cyan: "#48968c",
		},
		light: {
			bg: "#faf9f5", sidebar: "#f5f4ed", panel: "#ffffff", element: "#f0eee6",
			text: "#141413", muted: "#6b6a64", accent: "#c15f3c",
			red: "#ab2b3f", orange: "#a87200", yellow: "#7a7800", green: "#2c7a39",
			blue: "#5769f7", purple: "#8700ff", cyan: "#006666",
		},
	},
	{
		id: "catppuccin",
		label: "Catppuccin",
		dark: {
			bg: "#1e1e2e", sidebar: "#181825", panel: "#24243a", element: "#313244",
			text: "#cdd6f4", muted: "#a6adc8", accent: "#cba6f7",
			red: "#f38ba8", orange: "#fab387", yellow: "#f9e2af", green: "#a6e3a1",
			blue: "#89b4fa", purple: "#cba6f7", cyan: "#94e2d5",
		},
		light: {
			bg: "#eff1f5", sidebar: "#e6e9ef", panel: "#f5f6f9", element: "#dce0e8",
			text: "#474a63", muted: "#696c81", accent: "#8839ef",
			red: "#d20f39", orange: "#f15800", yellow: "#c77800", green: "#3d9d28",
			blue: "#1e66f5", purple: "#8839ef", cyan: "#179299",
		},
	},
	{
		id: "gruvbox",
		label: "Gruvbox",
		dark: {
			bg: "#282828", sidebar: "#1d2021", panel: "#32302f", element: "#3c3836",
			text: "#ebdbb2", muted: "#a89984", accent: "#83a598",
			red: "#fb4934", orange: "#fe8019", yellow: "#fabd2f", green: "#b8bb26",
			blue: "#83a598", purple: "#d3869b", cyan: "#8ec07c",
		},
		light: {
			bg: "#fbf1c7", sidebar: "#f2e5bc", panel: "#f9f5d7", element: "#ebdbb2",
			text: "#3c3836", muted: "#776a5f", accent: "#076678",
			red: "#9d0006", orange: "#af3a03", yellow: "#b57614", green: "#79740e",
			blue: "#076678", purple: "#8f3f71", cyan: "#427b58",
		},
	},
] as const satisfies readonly ThemeDefinition[];

export type ThemeStyle = (typeof THEMES)[number]["id"];

export const DEFAULT_THEME_STYLE: ThemeStyle = "orchestrate";

const THEME_IDS = new Set<string>(THEMES.map((theme) => theme.id));

export function isThemeStyle(value: unknown): value is ThemeStyle {
	return typeof value === "string" && THEME_IDS.has(value);
}

export function getThemeDefinition(id: ThemeStyle): ThemeDefinition {
	return THEMES.find((theme) => theme.id === id) ?? THEMES[0];
}
