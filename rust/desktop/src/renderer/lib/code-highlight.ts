/**
 * Syntax highlighting for fenced code in assistant replies (highlight.js via
 * rehype-highlight). It emits the same `hljs-*` classes the main app colours in
 * `frontend/src/renderer/components/chat/code-theme.css`, and styles.css maps
 * them onto the shared terminal palette, so both apps colour code alike.
 *
 * Only labelled fences are highlighted: guessing a language is slow and often
 * wrong, and the main app renders unlabelled fences plain too. Tool calls and
 * file reads are not markdown and are never highlighted.
 */

import type { Element, Root } from "hast";
import type { LanguageFn } from "highlight.js";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import powershell from "highlight.js/lib/languages/powershell";
import { common } from "lowlight";
import type { Options as MarkdownOptions } from "react-markdown";
import rehypeHighlight, { type Options } from "rehype-highlight";
import { visit } from "unist-util-visit";

type PluggableList = NonNullable<MarkdownOptions["rehypePlugins"]>;

// highlight.js's `shell` grammar is for terminal sessions: it colours only
// lines that start with a `$` prompt, so a ```shell block of plain commands
// would stay grey. Agents mean a script, so those labels use bash.
const { shell: _session, ...base } = common;
const LANGUAGES: Record<string, LanguageFn> = { ...base, dockerfile, powershell };
const ALIASES: Record<string, string[]> = { bash: ["shell", "console", "terminal", "shellscript"] };
const PLAIN = ["text", "txt", "plain", "plaintext", "log", "ansi", "output"];

/** Above this size a block renders plain, so a huge paste can't stall a reply. */
export const MAX_HIGHLIGHT_CHARS = 100_000;

function codeLength(node: Element): number {
	let length = 0;
	visit(node, "text", (text) => {
		length += text.value.length;
	});
	return length;
}

/** Marks oversized blocks `no-highlight`, which rehype-highlight skips. */
function skipOversized() {
	return (tree: Root) => {
		visit(tree, "element", (node, _index, parent) => {
			if (node.tagName !== "code" || parent?.type !== "element" || parent.tagName !== "pre") return;
			if (codeLength(node) > MAX_HIGHLIGHT_CHARS) node.properties.className = ["no-highlight"];
		});
	};
}

const options: Options = { languages: LANGUAGES, aliases: ALIASES, plainText: PLAIN, detect: false };

export const highlightPlugins: PluggableList = [skipOversized, [rehypeHighlight, options]];
