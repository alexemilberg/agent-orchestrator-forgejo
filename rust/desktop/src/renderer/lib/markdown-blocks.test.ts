import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { describe, expect, it } from "vitest";
import { splitBlocks, type BlockSplit } from "./markdown-blocks";

const SAMPLE = [
	"Intro paragraph with **bold** and `code`.",
	"Setext heading",
	"---",
	"- tight item",
	"- another",
	"",
	"1. loose item",
	"",
	"2. second loose item",
	"   with a continuation",
	"",
	"   - nested",
	"",
	"> a quote",
	"lazily continued",
	"",
	"| a | b |",
	"|---|---|",
	"| 1 | 2 |",
	"",
	"    indented code",
	"",
	"```ts",
	"const x = 1;",
	"",
	"const y = 2;",
	"```",
	"Emoji 🎉 and wide ✓ text",
	"===",
	"<div>raw html</div>",
	"",
	"***",
	"Last words.",
].join("\n");

// The whitespace a whole render puts between two blocks does not show.
const AFTER_BLOCK = /(<\/(?:h\d|p|ul|ol|li|pre|table|blockquote)>|<hr\/>)\s+/g;
const BEFORE_BLOCK = /\s+(?=<(?:h\d|p|ul|ol|pre|table|blockquote|hr)[\s>/])/g;
const html = (text: string) =>
	renderToStaticMarkup(createElement(ReactMarkdown, { remarkPlugins: [remarkGfm] }, text))
		.replace(AFTER_BLOCK, "$1")
		.replace(BEFORE_BLOCK, "");
const htmlOfBlocks = (blocks: string[]) => blocks.map(html).join("");

/** Feeds `text` in `step`-sized pieces, as a stream would. */
function stream(text: string, step: number): BlockSplit[] {
	const out: BlockSplit[] = [];
	let split: BlockSplit | undefined;
	for (let end = 1; end <= text.length; end += step) {
		split = splitBlocks(text.slice(0, end), split);
		out.push(split);
	}
	split = splitBlocks(text, split);
	out.push(split);
	return out;
}

describe("splitBlocks", () => {
	it("splits a reply at its top-level blocks", () => {
		const { blocks } = splitBlocks("# Title\n\nOne paragraph.\n\n- a\n- b\n\n```js\nx\n```\n");
		expect(blocks).toEqual(["# Title\n\n", "One paragraph.\n\n", "- a\n- b\n\n", "```js\nx\n```\n"]);
	});

	it("rejoins to the text and renders as the whole does, at every step of a stream", () => {
		for (const text of [SAMPLE, SAMPLE.replace(/\n/g, "\r\n")]) {
			for (const split of stream(text, 1)) {
				expect(split.blocks.join("")).toBe(split.text);
				expect(htmlOfBlocks(split.blocks)).toBe(html(split.text));
			}
		}
	});

	it("carries a split over as the same split from scratch", () => {
		for (const split of stream(SAMPLE, 1)) {
			expect(split.blocks).toEqual(splitBlocks(split.text).blocks);
		}
	});

	it("reuses the settled blocks when the text grows", () => {
		const first = splitBlocks("Para one.\n\nPara two\n");
		const next = splitBlocks("Para one.\n\nPara two\ncontinues", first);
		expect(next.blocks[0]).toBe(first.blocks[0]);
		expect(next.blocks).toEqual(["Para one.\n\n", "Para two\ncontinues"]);
	});

	it("keeps a block open while the next one could still join it", () => {
		const list = splitBlocks("1. one\n\n2");
		expect(list.blocks).toEqual(["1. one\n\n2"]);
		expect(splitBlocks("1. one\n\n2. two\n", list).blocks).toEqual(["1. one\n\n2. two\n"]);
	});

	it("starts over when the text is not an extension", () => {
		const first = splitBlocks("Para one.\n\nPara two\n");
		expect(splitBlocks("Other.\n\nText\n", first).blocks).toEqual(["Other.\n\n", "Text\n"]);
	});

	it("keeps a reply with link definitions or footnotes whole", () => {
		const refs = "See [the docs][d].\n\nMore.\n\n[d]: https://example.com\n";
		expect(splitBlocks(refs).blocks).toEqual([refs]);
		const notes = "A claim.[^1]\n\nMore.\n\n[^1]: The source.\n";
		expect(splitBlocks(notes).blocks).toEqual([notes]);
	});

	it("handles empty and blank text", () => {
		expect(splitBlocks("").blocks).toEqual([""]);
		expect(splitBlocks("\n\n").blocks).toEqual(["\n\n"]);
	});
});
