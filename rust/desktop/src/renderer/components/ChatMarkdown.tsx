import { memo } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { codeBlockInfo, highlightPlugins } from "../lib/code-highlight";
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

const STREAMING_PLUGINS = [...highlightPlugins, streamFade];

/**
 * An assistant reply as GitHub-flavored markdown. Links open in the user's
 * browser (the main process routes `https:` pop-ups there and blocks the
 * rest); raw HTML in the reply is not rendered. Code blocks get a header with
 * their language, wrap and copy; labelled ones are syntax highlighted. While
 * `streaming`, new words fade in (lib/stream-fade).
 */
export const ChatMarkdown = memo(function ChatMarkdown({ text, streaming = false }: { text: string; streaming?: boolean }) {
	return (
		<div className="chat-markdown" data-streaming={streaming || undefined}>
			<ReactMarkdown remarkPlugins={[remarkGfm]} rehypePlugins={streaming ? STREAMING_PLUGINS : highlightPlugins} components={COMPONENTS}>
				{text}
			</ReactMarkdown>
		</div>
	);
});
