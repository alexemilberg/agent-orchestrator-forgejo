import { useEffect, useState } from "react";
import { CircleAlert, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { AgentAccountLimitWindow } from "../../shared/bridge";
import type { ClaudeUsageState } from "../hooks";
import { formatCountdown, formatResetTime, limitSeverity, roundPercent, usageView, type LimitSeverity } from "../lib/usage-limits";

/** The bar and its percent share the context meter's colours: amber when low on room, red when out. */
const TONE: Record<LimitSeverity, string> = {
	normal: "text-logo-accent",
	warn: "text-status-in-review",
	critical: "text-status-exited",
};

const PERCENT: Record<LimitSeverity, string> = {
	normal: "text-foreground",
	warn: "text-status-in-review",
	critical: "text-status-exited",
};

/** The current time, moved on every 30 s so countdowns stay right. */
function useNow(): Date {
	const [now, setNow] = useState(() => new Date());
	useEffect(() => {
		const timer = window.setInterval(() => setNow(new Date()), 30_000);
		return () => window.clearInterval(timer);
	}, []);
	return now;
}

/**
 * Claude's usage limits in the sidebar, above the daemon status: the
 * five-hour session and the week (plus any model-specific weeks the plan
 * has), each as a percent, the time until it resets and a thin bar.
 */
export function UsageMeters({ usage }: { usage: ClaudeUsageState }) {
	const now = useNow();
	const view = usageView(usage.account, usage.error);
	return (
		<section aria-label="Claude usage" data-usage-meters="" className="shrink-0 border-t border-border px-3 pt-1 pb-2.5">
			<div className="flex h-7 items-center gap-1.5">
				<span className="text-caption text-muted-foreground">Usage</span>
				{view.kind === "limits" && view.plan ? <span className="truncate text-caption text-passive">Claude {view.plan}</span> : null}
				{view.kind === "limits" && view.stale ? (
					// The limits shown are from an earlier reading; the tooltip says why.
					<span title={view.stale} className="flex shrink-0 text-status-in-review">
						<CircleAlert aria-hidden size={12} />
						<span className="sr-only">{view.stale}</span>
					</span>
				) : null}
				<Button
					variant="quiet"
					size="icon-xs"
					aria-label="Refresh usage"
					title="Refresh usage"
					onClick={usage.refresh}
					disabled={usage.refreshing}
					className="ml-auto -mr-1.5"
				>
					<RefreshCw className={cn(usage.refreshing && "animate-spin motion-reduce:animate-none")} />
				</Button>
			</div>
			{view.kind === "limits" ? (
				<ul className="m-0 flex list-none flex-col gap-2 p-0">
					{view.windows.map((w) => (
						<LimitRow key={w.id} window={w} now={now} />
					))}
				</ul>
			) : (
				<p className="m-0 truncate text-caption text-passive" title={view.kind === "message" ? view.detail : undefined}>
					{view.kind === "message" ? view.text : "Checking limits…"}
				</p>
			)}
		</section>
	);
}

function LimitRow({ window: w, now }: { window: AgentAccountLimitWindow; now: Date }) {
	const percent = roundPercent(w.usedPercent);
	const severity = limitSeverity(w.usedPercent);
	const countdown = formatCountdown(w.resetsAt, now);
	const resets = w.resetsAt && countdown ? `Resets ${formatResetTime(w.resetsAt, now)}` : undefined;
	return (
		<li title={resets} data-limit-window={w.id}>
			<div className="flex items-baseline justify-between gap-2 text-caption">
				<span className="truncate text-muted-foreground">{w.label}</span>
				<span className="shrink-0 tabular-nums">
					<span className={PERCENT[severity]}>{percent}%</span>
					{countdown ? <span className="text-passive"> · {countdown}</span> : null}
				</span>
			</div>
			<div
				role="progressbar"
				aria-label={`${w.label} used`}
				aria-valuemin={0}
				aria-valuemax={100}
				aria-valuenow={percent}
				aria-valuetext={countdown ? `${percent}%, resets in ${countdown}` : `${percent}%`}
				className="mt-1 h-1 overflow-hidden rounded-full bg-foreground/10"
			>
				<div
					className={cn("h-full origin-left rounded-full bg-current transition-transform duration-slow motion-reduce:transition-none", TONE[severity])}
					style={{ transform: `scaleX(${Math.max(0, Math.min(100, w.usedPercent)) / 100})` }}
				/>
			</div>
		</li>
	);
}
