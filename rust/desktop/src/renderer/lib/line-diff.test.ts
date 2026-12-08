import { describe, expect, it } from "vitest";
import { countChanges, diffLines, splitLines, withContext, type DiffLine } from "./line-diff";

const show = (lines: DiffLine[]) => lines.map((l) => `${l.kind === "add" ? "+" : l.kind === "del" ? "-" : " "}${l.text}`);

describe("splitLines", () => {
	it("drops one final newline and folds CRLF", () => {
		expect(splitLines("")).toEqual([]);
		expect(splitLines("a\nb\n")).toEqual(["a", "b"]);
		expect(splitLines("a\r\nb")).toEqual(["a", "b"]);
		expect(splitLines("a\n\n")).toEqual(["a", ""]);
	});
});

describe("diffLines", () => {
	it("keeps shared lines and marks the change", () => {
		expect(show(diffLines("a\nb\nc\n", "a\nB\nc\n"))).toEqual([" a", "-b", "+B", " c"]);
	});

	it("numbers each line on its own side", () => {
		const lines = diffLines("a\nb\nc\n", "a\nB\nc\nd\n");
		expect(lines.map((l) => [l.kind, l.oldNo, l.newNo])).toEqual([
			["same", 1, 1],
			["del", 2, undefined],
			["add", undefined, 2],
			["same", 3, 3],
			["add", undefined, 4],
		]);
	});

	it("handles a new file and a deleted one", () => {
		expect(show(diffLines("", "x\ny\n"))).toEqual(["+x", "+y"]);
		expect(show(diffLines("x\ny\n", ""))).toEqual(["-x", "-y"]);
	});

	it("finds the shortest script inside the changed middle", () => {
		const lines = diffLines("x\na\ny\nb\nz\n", "x\nb\ny\na\nz\n");
		expect(countChanges(lines)).toEqual({ additions: 2, deletions: 2 });
		// Several scripts are this short; any keeps x and z and one middle line.
		const kept = lines.filter((l) => l.kind === "same").map((l) => l.text);
		expect(kept).toHaveLength(3);
		expect([kept[0], kept[2]]).toEqual(["x", "z"]);
	});

	it("rebuilds both sides", () => {
		const old = "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\n";
		const next = "fn a() {}\nfn c() {}\nfn x() {}\nfn d() {}\nfn e() {}\n";
		const lines = diffLines(old, next);
		expect(lines.filter((l) => l.kind !== "add").map((l) => l.text)).toEqual(splitLines(old));
		expect(lines.filter((l) => l.kind !== "del").map((l) => l.text)).toEqual(splitLines(next));
	});

	it("counts a huge rewrite as replaced without matching every line", () => {
		const old = Array.from({ length: 3000 }, (_, i) => `old ${i}`).join("\n");
		const next = Array.from({ length: 3000 }, (_, i) => `new ${i}`).join("\n");
		expect(countChanges(diffLines(old, next, 100))).toEqual({ additions: 3000, deletions: 3000 });
	});
});

describe("withContext", () => {
	it("folds long unchanged runs and keeps context around changes", () => {
		const old = Array.from({ length: 20 }, (_, i) => `l${i}`).join("\n");
		const next = old.replace("l10", "L10");
		const rows = withContext(diffLines(old, next), 2);
		expect(rows[0]).toEqual({ kind: "gap", count: 8 });
		expect(rows.slice(1, 7).map((r) => (r.kind === "gap" ? "gap" : r.text))).toEqual(["l8", "l9", "l10", "L10", "l11", "l12"]);
		expect(rows.at(-1)).toEqual({ kind: "gap", count: 7 });
	});

	it("shows nothing for identical text", () => {
		expect(withContext(diffLines("a\n", "a\n"))).toEqual([]);
	});
});
