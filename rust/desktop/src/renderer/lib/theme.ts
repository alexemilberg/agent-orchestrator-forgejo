/**
 * The app's appearance: a light/dark mode (or the system's) and a named color
 * theme. Both are stored in localStorage, which every window shares, and
 * applied as attributes on <html>:
 *
 *   data-theme="light|dark"     the resolved mode (tokens.css, Tailwind `dark:`)
 *   data-style-theme="<id>"     a named theme; absent for Orchestrate, which
 *                               tokens.css owns
 *
 * Named themes get their tokens from one stylesheet theme-tokens.ts builds.
 */
import { useSyncExternalStore } from "react";
import { isThemeMode, type ThemeMode, type WindowTheme } from "../../shared/window-theme";
import { DEFAULT_THEME_STYLE, getThemeDefinition, isThemeStyle, type ThemeStyle } from "./theme-palettes";
import { installThemeStylesheet } from "./theme-tokens";

export type { ThemeMode, ThemeStyle };
export type ResolvedMode = "light" | "dark";
export type ThemeSettings = { mode: ThemeMode; style: ThemeStyle };

export const THEME_MODE_KEY = "orc.theme";
export const THEME_STYLE_KEY = "orc.theme-style";

function storage(): Storage | null {
	try {
		return typeof window === "undefined" ? null : window.localStorage;
	} catch {
		return null;
	}
}

export function readThemeSettings(store: Pick<Storage, "getItem"> | null = storage()): ThemeSettings {
	const mode = store?.getItem(THEME_MODE_KEY);
	const style = store?.getItem(THEME_STYLE_KEY);
	return { mode: isThemeMode(mode) ? mode : "system", style: isThemeStyle(style) ? style : DEFAULT_THEME_STYLE };
}

const SYSTEM_LIGHT = "(prefers-color-scheme: light)";

function systemMode(): ResolvedMode {
	if (typeof window === "undefined" || !window.matchMedia) return "dark";
	return window.matchMedia(SYSTEM_LIGHT).matches ? "light" : "dark";
}

export function resolveMode(mode: ThemeMode, system: () => ResolvedMode = systemMode): ResolvedMode {
	return mode === "system" ? system() : mode;
}

/** What the native window should show for these settings. */
export function windowTheme(settings: ThemeSettings, resolved: ResolvedMode): WindowTheme {
	return { mode: settings.mode, background: getThemeDefinition(settings.style)[resolved].bg };
}

let current: ThemeSettings = { mode: "system", style: DEFAULT_THEME_STYLE };
const listeners = new Set<() => void>();
let sendToWindow: ((theme: WindowTheme) => void) | undefined;

/** Sets the <html> attributes and tells the main process. */
function apply(settings: ThemeSettings): void {
	current = settings;
	const resolved = resolveMode(settings.mode);
	const root = document.documentElement;
	root.dataset.theme = resolved;
	root.style.colorScheme = resolved;
	if (settings.style === DEFAULT_THEME_STYLE) {
		delete root.dataset.styleTheme;
	} else {
		installThemeStylesheet();
		root.dataset.styleTheme = settings.style;
	}
	sendToWindow?.(windowTheme(settings, resolved));
	for (const listener of listeners) listener();
}

/**
 * Applies a change as one cut: transitions are held off while the tokens swap
 * (styles.css), so hovered buttons and fields do not tween between palettes.
 */
function applyInstantly(settings: ThemeSettings): void {
	const root = document.documentElement;
	root.dataset.themeTransition = "active";
	apply(settings);
	requestAnimationFrame(() => requestAnimationFrame(() => delete root.dataset.themeTransition));
}

/**
 * Applies the stored theme before the first paint and keeps it current: with
 * the system's mode, and with a change made in another window. Call once per
 * window, before styles load.
 */
export function startTheme(send?: (theme: WindowTheme) => void): void {
	sendToWindow = send;
	apply(readThemeSettings());
	window.matchMedia?.(SYSTEM_LIGHT).addEventListener("change", () => {
		if (current.mode === "system") applyInstantly(current);
	});
	window.addEventListener("storage", (event) => {
		if (event.key === THEME_MODE_KEY || event.key === THEME_STYLE_KEY) applyInstantly(readThemeSettings());
	});
}

export function setThemeMode(mode: ThemeMode): void {
	storage()?.setItem(THEME_MODE_KEY, mode);
	applyInstantly({ ...current, mode });
}

export function setThemeStyle(style: ThemeStyle): void {
	storage()?.setItem(THEME_STYLE_KEY, style);
	applyInstantly({ ...current, style });
}

function subscribe(listener: () => void): () => void {
	listeners.add(listener);
	return () => listeners.delete(listener);
}

/** The current settings; re-renders when they change in any window. */
export function useThemeSettings(): ThemeSettings {
	return useSyncExternalStore(subscribe, () => current);
}
