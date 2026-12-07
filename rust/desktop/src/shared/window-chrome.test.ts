import { describe, expect, it } from "vitest";
import {
	browserWindowChrome,
	chromePlatform,
	paintsOuterBorder,
	resizeBounds,
	showsCaptionButtons,
	showsResizeEdges,
	validateWindowBounds,
	WINDOW_MIN,
	type WindowBounds,
} from "./window-chrome";

const box: WindowBounds = { x: 100, y: 80, width: 800, height: 600 };

describe("chromePlatform", () => {
	it("reads process and browser platform strings", () => {
		expect(chromePlatform("darwin")).toBe("darwin");
		expect(chromePlatform("MacIntel")).toBe("darwin");
		expect(chromePlatform("win32")).toBe("win32");
		expect(chromePlatform("Win32")).toBe("win32");
		expect(chromePlatform("linux")).toBe("linux");
		expect(chromePlatform("Linux x86_64")).toBe("linux");
		expect(chromePlatform("")).toBe("win32");
	});
});

describe("frame decisions", () => {
	const restored = { maximized: false, fullScreen: false };
	const maximized = { maximized: true, fullScreen: false };

	it("paints caption buttons everywhere except macOS", () => {
		expect(showsCaptionButtons("win32")).toBe(true);
		expect(showsCaptionButtons("linux")).toBe(true);
		expect(showsCaptionButtons("darwin")).toBe(false);
	});

	it("paints the border until the window is maximized, fullscreen, or on macOS", () => {
		expect(paintsOuterBorder("win32", restored)).toBe(true);
		expect(paintsOuterBorder("linux", restored)).toBe(true);
		expect(paintsOuterBorder("win32", maximized)).toBe(false);
		expect(paintsOuterBorder("win32", { maximized: false, fullScreen: true })).toBe(false);
		expect(paintsOuterBorder("darwin", restored)).toBe(false);
	});

	it("paints resize edges only on a restored Linux window", () => {
		expect(showsResizeEdges("linux", restored)).toBe(true);
		expect(showsResizeEdges("linux", maximized)).toBe(false);
		expect(showsResizeEdges("win32", restored)).toBe(false);
	});

	it("drops the system title bar on Windows and Linux and insets the macOS lights", () => {
		expect(browserWindowChrome("win32")).toMatchObject({ frame: false, thickFrame: true, roundedCorners: true });
		expect(browserWindowChrome("linux").frame).toBe(false);
		expect(browserWindowChrome("darwin")).toEqual({
			frame: true,
			titleBarStyle: "hiddenInset",
			trafficLightPosition: { x: 12, y: 11 },
		});
	});
});

describe("validateWindowBounds", () => {
	it("rounds a box at or above the minimum", () => {
		expect(validateWindowBounds({ x: 1.4, y: 2.6, width: 720, height: 480.2 })).toEqual({
			x: 1,
			y: 3,
			width: 720,
			height: 480,
		});
	});

	it("rejects a short, huge, or non-numeric box", () => {
		expect(validateWindowBounds({ x: 0, y: 0, width: WINDOW_MIN.width - 1, height: 480 })).toBeNull();
		expect(validateWindowBounds({ x: 0, y: 0, width: 20000, height: 480 })).toBeNull();
		expect(validateWindowBounds({ x: 0, y: 0, width: 800, height: Number.NaN })).toBeNull();
		expect(validateWindowBounds(null)).toBeNull();
	});
});

describe("resizeBounds", () => {
	it("grows the east and south edges", () => {
		expect(resizeBounds(box, "se", 40, 25, WINDOW_MIN)).toEqual({ x: 100, y: 80, width: 840, height: 625 });
	});

	it("moves the west edge and keeps the east edge when clamped", () => {
		const shrunk = resizeBounds({ ...box, width: 800 }, "w", 200, 0, WINDOW_MIN);
		expect(shrunk.width).toBe(WINDOW_MIN.width);
		expect(shrunk.x + shrunk.width).toBe(box.x + box.width);
	});

	it("moves the north edge and keeps the south edge when clamped", () => {
		const shrunk = resizeBounds(box, "n", 0, 400, WINDOW_MIN);
		expect(shrunk.height).toBe(WINDOW_MIN.height);
		expect(shrunk.y + shrunk.height).toBe(box.y + box.height);
	});

	it("ignores a non-finite drag", () => {
		expect(resizeBounds(box, "e", Number.NaN, 10, WINDOW_MIN)).toEqual(box);
	});
});
