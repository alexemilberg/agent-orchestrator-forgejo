import { memo, useMemo, useRef } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { codeBlockInfo, highlightPlugins } from "../lib/code-highlight";
import { splitBlocks, type BlockSplit } from "../lib/markdown-blocks";
import { streamFade } from "../lib/stream-fade";
import { CodeBlock } from "./CodeBlock";

// Constant, so a re-render (every streamed update) keeps links and code
// blocks mounted instead of seeing new component types and remounting them.
const COMPONENTS: Components = {
	a: ({ href, children }) => (
		<a href={href} target="_blank" rel="noreferrer noopener">
			{children}
		</a>
	),
	pre: ({ node, children }) => {
		const { language, code } = codeBlockInfo(node);
		return (
			<CodeBlock language={language} code={code}>
				<pre>{children}</pre>
			</CodeBlock>
		);
	},
};

const REMARK_PLUGINS = [remarkGfm];
const STREAMING_PLUGINS = [...highlightPlugins, streamFade];

/**
 * An assistant reply as GitHub-flavored markdown. Links open in the user's
 * browser (the main process routes `https:` pop-ups there and blocks the
 * rest); raw HTML in the reply is not rendered. Code blocks get a header with
 * their language, wrap and copy; labelled ones are syntax highlighted. While
 * `streaming`, new words fade in (lib/stream-fade).
 *
 * Each top-level block renders on its own (lib/markdown-blocks), so a streamed
 * update parses and highlights only the block still growing, not the whole
 * reply. Blocks are keyed by position: a settled block keeps its elements.
 */
export const ChatMarkdown = memo(function ChatMarkdown({ text, streaming = false }: { text: string; streaming?: boolean }) {
	const split = useRef<BlockSplit | undefined>(undefined);
	const blocks = useMemo(() => {
		split.current = splitBlocks(text, split.current);
		return split.current.blocks;
	}, [text]);
	const plugins = streaming ? STREAMING_PLUGINS : highlightPlugins;
	return (
		<div className="chat-markdown" data-streaming={streaming || undefined}>
			{blocks.map((block, i) => (
				<MarkdownBlock key={i} text={block} plugins={plugins} />
			))}
		</div>
	);
});

const MarkdownBlock = memo(function MarkdownBlock({ text, plugins }: { text: string; plugins: typeof highlightPlugins }) {
	return (
		<ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={plugins} components={COMPONENTS}>
			{text}
		</ReactMarkdown>
	);
});
