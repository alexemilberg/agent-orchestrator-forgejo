import { Check, Copy } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { getBridge } from "../bridge";
import { Button } from "./ui/button";

/** Long enough to be noticed, short enough that a second copy reads as a second copy. */
const CONFIRM_MS = 1400;

/**
 * Icon-only copy, confirming only what actually happened: a check once the
 * text is on the clipboard, and nothing when copying failed (a false "Copied"
 * costs the user the text they thought they had). Mirrors the main app's
 * chat/CopyButton; the label shows as a native tooltip.
 */
export function CopyButton({ text, label, className }: { text: string | (() => string); label: string; className?: string }) {
	const [copied, setCopied] = useState(false);
	const timer = useRef<ReturnType<typeof setTimeout>>(undefined);

	useEffect(() => () => clearTimeout(timer.current), []);

	const copy = useCallback(() => {
		void getBridge()
			.copyText(typeof text === "function" ? text() : text)
			.then((ok) => {
				if (!ok) return;
				setCopied(true);
				clearTimeout(timer.current);
				timer.current = setTimeout(() => setCopied(false), CONFIRM_MS);
			});
	}, [text]);

	const name = copied ? "Copied" : label;
	return (
		<Button type="button" variant="quiet" size="icon-xs" onClick={copy} aria-label={name} title={name} className={className}>
			{copied ? <Check aria-hidden="true" className="size-3.5 text-success" /> : <Copy aria-hidden="true" className="size-3.5" />}
		</Button>
	);
}
