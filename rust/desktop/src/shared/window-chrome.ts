// The slim app paints its own window frame (border + header) instead of the
// system title bar. These helpers stay free of Electron so the renderer and
// the main process share one decision.

/**
 * Small, so the window can follow a tiling compositor's tile (Hyprland, Sway):
 * those size the window themselves, and above this floor Electron would keep
 * drawing at its minimum and the tile would cut the page off. On a floating
 * desktop it only stops the window being dragged down to a sliver.
 */
export const WINDOW_MIN = { width: 400, height: 320 } as const;
export const WINDOW_DEFAULT = { width: 1100, height: 720 } as const;

/** Top-left of the macOS traffic lights, centred in the 36px header. */
export const MAC_TRAFFIC_LIGHT = { x: 12, y: 11 } as const;
/** Header padding that keeps the caption clear of those buttons. */
export const MAC_TRAFFIC_CLEARANCE = 78;

export interface DesktopWindowState {
	maximized: boolean;
	fullScreen: boolean;
}

/** The pointer in the page's coordinates, and whether the user is moving the window. */
export interface CursorPoint {
	x: number;
	y: number;
	moving: boolean;
}

export interface WindowBounds {
	x: number;
	y: number;
	width: number;
	height: number;
}

export type WindowControl = "minimize" | "toggle-maximize" | "close";

export type ChromePlatform = "darwin" | "win32" | "linux";

export const RESIZE_EDGES = ["n", "s", "e", "w", "ne", "nw", "se", "sw"] as const;
export type ResizeEdge = (typeof RESIZE_EDGES)[number];

export interface WindowChromeOptions {
	frame: boolean;
	titleBarStyle?: "hiddenInset";
	trafficLightPosition?: { x: number; y: number };
	thickFrame?: boolean;
	roundedCorners?: boolean;
	autoHideMenuBar?: boolean;
}

/** `navigator.platform` ("Win32", "MacIntel") and `process.platform` both map. */
export function chromePlatform(platform: string): ChromePlatform {
	const value = platform.toLowerCase();
	if (value === "darwin" || value.includes("mac")) return "darwin";
	if (value === "linux" || value.includes("linux")) return "linux";
	return "win32";
}

/** macOS keeps the system traffic lights; Windows and Linux paint caption buttons. */
export function showsCaptionButtons(platform: ChromePlatform): boolean {
	return platform !== "darwin";
}

/**
 * Linux has no thick frame once the system border is gone, so the page paints
 * resize edges. Windows resizes through the system thick frame.
 */
export function showsResizeEdges(platform: ChromePlatform, state: DesktopWindowState): boolean {
	return platform === "linux" && !state.maximized && !state.fullScreen;
}

/** The painted border. macOS keeps the system window edge; a maximized window sits flush. */
export function paintsOuterBorder(platform: ChromePlatform, state: DesktopWindowState): boolean {
	return platform !== "darwin" && !state.maximized && !state.fullScreen;
}

export function browserWindowChrome(platform: string): WindowChromeOptions {
	if (chromePlatform(platform) === "darwin") {
		return {
			frame: true,
			titleBarStyle: "hiddenInset",
			trafficLightPosition: { x: MAC_TRAFFIC_LIGHT.x, y: MAC_TRAFFIC_LIGHT.y },
		};
	}
	return {
		frame: false,
		thickFrame: true,
		roundedCorners: true,
		autoHideMenuBar: true,
	};
}

export function isWindowControl(value: unknown): value is WindowControl {
	return value === "minimize" || value === "toggle-maximize" || value === "close";
}

function finite(value: unknown): value is number {
	return typeof value === "number" && Number.isFinite(value);
}

/** A bounds payload the main process may apply. Rejects sizes below the window minimum. */
export function validateWindowBounds(raw: unknown): WindowBounds | null {
	if (!raw || typeof raw !== "object") return null;
	const box = raw as Record<string, unknown>;
	if (!finite(box.x) || !finite(box.y) || !finite(box.width) || !finite(box.height)) return null;
	if (box.width < WINDOW_MIN.width || box.height < WINDOW_MIN.height) return null;
	if (box.width > 16000 || box.height > 16000) return null;
	return {
		x: Math.round(box.x),
		y: Math.round(box.y),
		width: Math.round(box.width),
		height: Math.round(box.height),
	};
}

const EDGE_WEST = new Set<ResizeEdge>(["w", "nw", "sw"]);
const EDGE_EAST = new Set<ResizeEdge>(["e", "ne", "se"]);
const EDGE_NORTH = new Set<ResizeEdge>(["n", "ne", "nw"]);
const EDGE_SOUTH = new Set<ResizeEdge>(["s", "se", "sw"]);

/**
 * New bounds after dragging one edge. The opposite edge stays put when the
 * drag would shrink the window below `min`.
 */
export function resizeBounds(
	start: WindowBounds,
	edge: ResizeEdge,
	dx: number,
	dy: number,
	min: { width: number; height: number },
): WindowBounds {
	if (!Number.isFinite(dx) || !Number.isFinite(dy)) return { ...start };
	let { x, y, width, height } = start;
	if (EDGE_EAST.has(edge)) width += dx;
	if (EDGE_SOUTH.has(edge)) height += dy;
	if (EDGE_WEST.has(edge)) {
		x += dx;
		width -= dx;
	}
	if (EDGE_NORTH.has(edge)) {
		y += dy;
		height -= dy;
	}
	if (width < min.width) {
		if (EDGE_WEST.has(edge)) x -= min.width - width;
		width = min.width;
	}
	if (height < min.height) {
		if (EDGE_NORTH.has(edge)) y -= min.height - height;
		height = min.height;
	}
	return {
		x: Math.round(x),
		y: Math.round(y),
		width: Math.round(width),
		height: Math.round(height),
	};
}
