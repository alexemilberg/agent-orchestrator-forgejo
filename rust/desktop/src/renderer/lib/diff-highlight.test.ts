import type { ElementContent } from "hast";
import { describe, expect, it } from "vitest";
import { MAX_HIGHLIGHT_CHARS } from "./code-highlight";
import { highlightLines, languageForPath } from "./diff-highlight";
import { splitLines } from "./line-diff";

const textOf = (nodes: ElementContent[]): string => nodes.map((n) => (n.type === "text" ? n.value : n.type === "element" ? textOf(n.children) : "")).join("");
const classesOf = (nodes: ElementContent[]) => nodes.map((n) => (n.type === "element" ? (n.properties.className as string[])[0] : null));

describe("languageForPath", () => {
	it.each([
		["src/main.rs", "rs"],
		["src/App.tsx", "tsx"],
		["C:\\repo\\Script.PS1", "ps1"],
		["Cargo.toml", "toml"],
		["Cargo.lock", "ini"],
		["docker/Dockerfile", "dockerfile"],
		["Dockerfile.dev", "dockerfile"],
		["Makefile", "makefile"],
		["module.psm1", "powershell"],
	])("reads %s as %s", (path, language) => {
		expect(languageForPath(path)).toBe(language);
	});

	it.each(["notes.txt", "LICENSE", "photo.nosuchext", "a.constructor", "src/constructor", ""])("leaves %s plain", (path) => {
		expect(languageForPath(path)).toBeUndefined();
	});
});

describe("highlightLines", () => {
	it("keeps every line's text, at the index the diff uses", () => {
		const code = "/* one\r\n   two */\r\n\r\nconst s = `a\r\n${b}`;\r\n";
		const lines = highlightLines(code, "ts")!;
		const plain = splitLines(code);
		expect(plain.map((_, i) => textOf(lines[i]!))).toEqual(plain);
	});

	it("colours each line of a comment that spans lines", () => {
		const lines = highlightLines("/* one\n   two */\nlet x;", "ts")!;
		expect(classesOf(lines[0]!)).toEqual(["hljs-comment"]);
		expect(classesOf(lines[1]!)).toEqual(["hljs-comment"]);
		expect(classesOf(lines[2]!)[0]).toBe("hljs-keyword");
	});

	it("returns null without a language, without text, or over the size limit", () => {
		expect(highlightLines("let x;", undefined)).toBeNull();
		expect(highlightLines("", "ts")).toBeNull();
		expect(highlightLines("x".repeat(MAX_HIGHLIGHT_CHARS + 1), "ts")).toBeNull();
	});
});
