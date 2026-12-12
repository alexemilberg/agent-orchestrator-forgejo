import { describe, expect, it } from "vitest";
import { atPeekEdge } from "./edge-peek";

const box = { left: 1, right: 1001, top: 36, bottom: 800 };

describe("atPeekEdge", () => {
	it("finds the left edge, and the window border past it", () => {
		expect(atPeekEdge("left", box, 0, 400)).toBe(true);
		expect(atPeekEdge("left", box, 11, 400)).toBe(true);
		expect(atPeekEdge("left", box, 12, 400)).toBe(false);
	});

	it("finds the right edge", () => {
		expect(atPeekEdge("right", box, 1002, 400)).toBe(true);
		expect(atPeekEdge("right", box, 991, 400)).toBe(true);
		expect(atPeekEdge("right", box, 990, 400)).toBe(false);
	});

	it("finds the top edge across the box's width, in a thinner band", () => {
		expect(atPeekEdge("top", box, 500, 0)).toBe(true);
		expect(atPeekEdge("top", box, 500, 40)).toBe(true);
		expect(atPeekEdge("top", box, 500, 41)).toBe(false);
		expect(atPeekEdge("top", box, 1002, 36)).toBe(false);
	});

	it("ignores the title bar above and anything below the box", () => {
		expect(atPeekEdge("left", box, 0, 20)).toBe(false);
		expect(atPeekEdge("right", box, 1001, 801)).toBe(false);
	});
});
