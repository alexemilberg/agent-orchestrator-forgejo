import { memo } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { highlightPlugins } from "../lib/code-highlight";

/**
 * An assistant reply as GitHub-flavored markdown. Links open in the user's
 * browser (the main process routes `https:` pop-ups there and blocks the
 * rest); raw HTML in the reply is not rendered. Labelled code fences are
 * syntax highlighted.
 */
export const ChatMarkdown = memo(function ChatMarkdown({ text }: { text: string }) {
	return (
		<div className="chat-markdown">
			<ReactMarkdown
				remarkPlugins={[remarkGfm]}
				rehypePlugins={highlightPlugins}
				components={{
					a: ({ href, children }) => (
						<a href={href} target="_blank" rel="noreferrer noopener">
							{children}
						</a>
					),
				}}
			>
				{text}
			</ReactMarkdown>
		</div>
	);
});
