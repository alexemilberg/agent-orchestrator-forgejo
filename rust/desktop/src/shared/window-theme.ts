/**
 * What the renderer tells the main process about its theme, so the native
 * window matches it: `mode` drives `nativeTheme.themeSource` (scrollbars,
 * native menus, the macOS title bar) and `background` paints the window before
 * the page does, on startup and while resizing.
 */
export type ThemeMode = "light" | "dark" | "system";

export type WindowTheme = { mode: ThemeMode; background: string };

const MODES: ReadonlySet<string> = new Set(["light", "dark", "system"]);
const HEX = /^#[0-9a-f]{6}$/i;

/** The painted background before any theme was chosen: Orchestrate dark. */
export const DEFAULT_WINDOW_THEME: WindowTheme = { mode: "system", background: "#1c1b1a" };

export function isThemeMode(value: unknown): value is ThemeMode {
	return typeof value === "string" && MODES.has(value);
}

/** The theme as sent over IPC or read from disk, or null when it is malformed. */
export function validateWindowTheme(raw: unknown): WindowTheme | null {
	if (typeof raw !== "object" || raw === null) return null;
	const { mode, background } = raw as Record<string, unknown>;
	if (!isThemeMode(mode) || typeof background !== "string" || !HEX.test(background)) return null;
	return { mode, background: background.toLowerCase() };
}
