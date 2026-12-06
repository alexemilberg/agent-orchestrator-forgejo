import type { ConversationUsage } from "../../shared/bridge";
import { cn } from "@/lib/utils";
import { contextReading, formatTokens, type ContextSeverity } from "../lib/composer-settings";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "./ui/tooltip";

/**
 * How full the conversation's context window is, as a ring (after the main
 * app's chat/ContextMeter). The fill grows and its colour shifts at 70% and
 * 90%, so the state reads at a glance; the details are on hover or focus.
 * Hidden until the agent has reported a window.
 */
const RING: Record<ContextSeverity, string> = {
	normal: "text-logo-accent",
	warn: "text-status-in-review",
	critical: "text-status-exited",
};

const PERCENT: Record<ContextSeverity, string> = {
	normal: "text-foreground",
	warn: "text-status-in-review",
	critical: "text-status-exited",
};

export function ContextMeter({ usage }: { usage: ConversationUsage | null | undefined }) {
	const reading = contextReading(usage);
	if (!usage || !reading) return null;
	const { fraction, percent, severity } = reading;
	const exact = `${usage.contextUsed.toLocaleString()} / ${usage.contextWindow.toLocaleString()}`;

	return (
		<TooltipProvider>
			<Tooltip>
				<TooltipTrigger asChild>
					<div
						role="progressbar"
						tabIndex={0}
						aria-valuemin={0}
						aria-valuemax={100}
						aria-valuenow={percent}
						aria-label="Context window used"
						aria-valuetext={`${exact} tokens (${percent}%)`}
						data-context-meter=""
						className={cn(
							"inline-flex size-7 shrink-0 items-center justify-center rounded-full focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
							RING[severity],
						)}
					>
						<svg aria-hidden="true" className="size-5 -rotate-90" viewBox="0 0 24 24">
							{/* The whole track in a faint tint of the fill, so a partial ring reads as a gauge. */}
							<circle cx="12" cy="12" fill="none" r="9" stroke="currentColor" strokeWidth="3" strokeOpacity="0.22" />
							<circle
								cx="12"
								cy="12"
								fill="none"
								r="9"
								stroke="currentColor"
								strokeWidth="3"
								strokeLinecap="round"
								pathLength="100"
								// A nearly empty conversation keeps a visible sliver; zero stays an empty track.
								strokeDasharray={`${fraction > 0 ? Math.max(fraction * 100, 8) : 0} 100`}
								className="transition-[stroke-dasharray] duration-slow"
							/>
						</svg>
					</div>
				</TooltipTrigger>
				<TooltipContent side="top" className="w-64 rounded-lg border border-(--color-border-overlay) p-0 text-label">
					<div className="flex flex-col gap-2 px-3 pt-2.5 pb-3">
						<div className="flex items-baseline justify-between gap-4 text-control font-medium">
							<span className="text-foreground">Context window</span>
							<span className={cn("tabular-nums", PERCENT[severity])}>{percent}%</span>
						</div>
						<div aria-hidden="true" className="h-1 overflow-hidden rounded-full bg-foreground/10">
							<div className={cn("h-full origin-left rounded-full bg-current", RING[severity])} style={{ transform: `scaleX(${fraction})` }} />
						</div>
						<p className="m-0 tabular-nums text-muted-foreground">
							{formatTokens(usage.contextUsed)} / {formatTokens(usage.contextWindow)} tokens
						</p>
						{severity !== "normal" ? (
							<p className={cn("m-0", PERCENT[severity])}>
								{severity === "critical"
									? "The next turn may not fit. Starting a new chat will reclaim room."
									: "Room is running low. A long task may not fit."}
							</p>
						) : null}
					</div>
				</TooltipContent>
			</Tooltip>
		</TooltipProvider>
	);
}
