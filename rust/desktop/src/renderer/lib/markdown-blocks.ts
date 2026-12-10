/**
 * Splits a reply into its top-level markdown blocks (paragraphs, lists, code
 * blocks, tables, ...), so each can render on its own and a streamed update
 * re-renders only the block still growing.
 *
 * Appending text can change only the last block: once the first line of a
 * later block has ended, CommonMark has closed every block before it (until
 * then, that line may still turn out to continue the block before, so the
 * two stay together). So a split carries over
 * to the next, longer text, and only the text from its last block on is
 * parsed again. Reference-style link definitions and footnotes are the
 * exception (they reach across blocks), and a reply with either stays whole.
 */

import type { Root } from "mdast";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";

// The same syntax the reply renders with, so blocks split where rendering would.
const parser = unified().use(remarkParse).use(remarkGfm).freeze();

/** `[label]: url` definitions and `[^note]` footnotes. Loose on purpose: a false match only costs speed. */
const CROSS_BLOCK = /\]:|\[\^/;
const LINE_END = /[\r\n]/;

export interface BlockSplit {
	text: string;
	/** In order; joined, they are `text`. All but the last are final. */
	blocks: string[];
	/** Where the last block starts. */
	tailStart: number;
}

/** `text` in blocks, reusing `previous` when `text` extends it. */
export function splitBlocks(text: string, previous?: BlockSplit): BlockSplit {
	if (CROSS_BLOCK.test(text)) return { text, blocks: [text], tailStart: 0 };

	let blocks: string[] = [];
	let start = 0;
	if (previous && previous.tailStart > 0 && text.startsWith(previous.text.slice(0, previous.tailStart))) {
		blocks = previous.blocks.slice(0, -1);
		start = previous.tailStart;
	}

	const rest = text.slice(start);
	const tree = parser.parse(rest) as Root;
	let from = 0;
	// Each block runs to where the next begins; the first keeps any blank lines before it.
	for (const node of tree.children.slice(1)) {
		const at = node.position?.start.offset;
		if (at === undefined || at <= from) continue;
		// Until the next block's first line has ended it can still join this
		// one: `2` after a list is a paragraph, `2. more` is the list's next item.
		if (!LINE_END.test(rest.slice(at))) break;
		blocks.push(rest.slice(from, at));
		from = at;
	}
	blocks.push(rest.slice(from));
	return { text, blocks, tailStart: start + from };
}
