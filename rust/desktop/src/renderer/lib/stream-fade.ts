/**
 * Fades streamed text in, as the main app's chat does (its markdown renderer
 * fades each new token in over MOTION_MS.slow, 250 ms).
 *
 * While a reply streams, every word is wrapped in a `span.stream-word` that
 * runs a one-time fade when it mounts (styles.css). react-markdown keys
 * elements by tag and position among their siblings (`span-0`, `span-1`, ...),
 * so the words already on screen keep their elements as text is appended and
 * only the new ones mount, and fade. Code blocks are left alone (they render
 * through CodeBlock, highlighted); a finished reply renders without the spans.
 */

import type { Element, ElementContent, Root, Text } from "hast";
import { visit, SKIP } from "unist-util-visit";

const WORD = /\S+/g;

function wrapWords(text: Text): ElementContent[] {
	const out: ElementContent[] = [];
	let last = 0;
	for (const match of text.value.matchAll(WORD)) {
		const start = match.index ?? 0;
		if (start > last) out.push({ type: "text", value: text.value.slice(last, start) });
		out.push({ type: "element", tagName: "span", properties: { className: ["stream-word"] }, children: [{ type: "text", value: match[0] }] });
		last = start + match[0].length;
	}
	if (last < text.value.length) out.push({ type: "text", value: text.value.slice(last) });
	return out;
}

/** The rehype step; add it only while the reply is streaming. */
export function streamFade() {
	return (tree: Root) => {
		visit(tree, (node, index, parent) => {
			if (node.type === "element" && (node.tagName === "pre" || node.tagName === "code")) return SKIP;
			if (node.type !== "text" || !parent || index === undefined || !node.value.trim()) return;
			const words = wrapWords(node);
			(parent as Element | Root).children.splice(index, 1, ...(words as Element["children"]));
			// Continue after the inserted nodes.
			return [SKIP, index + words.length];
		});
	};
}
