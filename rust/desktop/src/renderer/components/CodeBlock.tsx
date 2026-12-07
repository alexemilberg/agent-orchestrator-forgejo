import { WrapText } from "lucide-react";
import { useState, type ReactNode } from "react";
import { CopyButton } from "./CopyButton";
import { Button } from "./ui/button";

/**
 * Wrapping is a reading preference, not a property of one block, so the last
 * choice seeds the next block (as in the main app). Deliberately not
 * persisted: reflowing every block on launch because of a choice made days
 * ago is worse than starting from the readable default.
 */
let preferredWrap = false;

/**
 * A fenced code block in a reply, following the main app's chat/ChatMarkdown
 * CodeBlock: the fence's language on the left, wrap and copy on the right
 * (always shown, never only on hover), and its own horizontal scroll. Long
 * lines scroll by default because a wrapped line of code is harder to read;
 * the toggle covers the single 300-character line.
 */
export function CodeBlock({ language, code, children }: { language?: string; code: string; children: ReactNode }) {
	const [wrap, setWrap] = useState(preferredWrap);
	return (
		<div className="chat-code my-2.5 flex min-w-0 flex-col overflow-hidden rounded-panel border border-border bg-background" data-wrap={wrap ? "true" : "false"}>
			<div className="flex min-h-10 min-w-0 items-center gap-2.5 pt-1 pr-2 pl-3">
				<span className="min-w-0 flex-1 truncate text-control leading-5 text-muted-foreground">{language || "text"}</span>
				<div className="flex items-center gap-0.5">
					<Button
						type="button"
						variant="quiet"
						size="icon-xs"
						onClick={() => {
							preferredWrap = !wrap;
							setWrap(!wrap);
						}}
						aria-pressed={wrap}
						aria-label="Wrap long lines"
						title="Wrap long lines"
					>
						<WrapText aria-hidden="true" className="size-3.5" />
					</Button>
					<CopyButton text={code} label="Copy code" />
				</div>
			</div>
			{children}
		</div>
	);
}
