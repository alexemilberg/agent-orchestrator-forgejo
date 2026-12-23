/**
 * Syntax highlighting for the file diff tab, with the same grammars and
 * `hljs-*` classes as code blocks in replies (lib/code-highlight). Each side of
 * an edit is highlighted whole and then cut into lines, so a string or comment
 * that runs over several lines keeps its colour on each of them.
 */

import type { Element, ElementContent, Root, RootContent } from "hast";
import { MAX_HIGHLIGHT_CHARS, lowlight } from "./code-highlight";

/** Extensions highlight.js does not know as a language name or alias. */
const EXTENSIONS: Record<string, string> = {
	bashrc: "bash",
	cts: "typescript",
	csproj: "xml",
	htm: "xml",
	props: "xml",
	psd1: "powershell",
	psm1: "powershell",
	pyi: "python",
	svelte: "xml",
	targets: "xml",
	vue: "xml",
	webmanifest: "json",
	zshrc: "bash",
};

const FILE_NAMES: Record<string, string> = {
	"cargo.lock": "ini",
	containerfile: "dockerfile",
	dockerfile: "dockerfile",
	gemfile: "ruby",
	gnumakefile: "makefile",
	makefile: "makefile",
	rakefile: "ruby",
};

/** The highlight.js language for a file, by its name; undefined when it should stay plain. */
export function languageForPath(path: string): string | undefined {
	const name = (path.split(/[\\/]/).pop() ?? "").toLowerCase();
	const known = Object.hasOwn(FILE_NAMES, name) ? FILE_NAMES[name] : name.startsWith("dockerfile.") ? "dockerfile" : undefined;
	if (known) return known;
	const dot = name.lastIndexOf(".");
	if (dot < 0) return undefined;
	const ext = name.slice(dot + 1);
	const language = Object.hasOwn(EXTENSIONS, ext) ? EXTENSIONS[ext] : ext;
	return language && language !== "txt" && lowlight.registered(language) ? language : undefined;
}

/**
 * The highlighted lines of `text`, indexed as `splitLines` (lib/line-diff)
 * splits it, or null when it stays plain: no known language, or too large.
 */
export function highlightLines(text: string, language: string | undefined): ElementContent[][] | null {
	if (!language || !text || text.length > MAX_HIGHLIGHT_CHARS) return null;
	return splitTree(lowlight.highlight(language, text.replace(/\r\n/g, "\n")));
}

/** Cuts a highlighted tree at its newlines; an element that spans lines is repeated on each. */
function splitTree(tree: Root): ElementContent[][] {
	const lines: ElementContent[][] = [[]];
	const add = (node: RootContent, parents: readonly Element[]) => {
		if (node.type === "element") {
			for (const child of node.children) add(child, [...parents, node]);
		} else if (node.type === "text") {
			node.value.split("\n").forEach((value, i) => {
				if (i > 0) lines.push([]);
				if (value) lines.at(-1)!.push(parents.reduceRight<ElementContent>((child, parent) => ({ ...parent, children: [child] }), { type: "text", value }));
			});
		}
	};
	for (const node of tree.children) add(node, []);
	return lines;
}
