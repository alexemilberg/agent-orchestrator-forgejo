import { cn } from "@/lib/utils";

const STATUS_MARK: Record<string, { letter: string; label: string; className: string }> = {
	added: { letter: "A", label: "Added", className: "text-success" },
	modified: { letter: "M", label: "Modified", className: "text-status-in-review" },
	deleted: { letter: "D", label: "Deleted", className: "text-error" },
	untracked: { letter: "U", label: "Untracked", className: "text-success" },
	conflicted: { letter: "!", label: "Conflicted", className: "text-error" },
	renamed: { letter: "R", label: "Renamed", className: "text-status-merged" },
};

/** How a file changed, as one colored letter (A, M, D, R, U, !); a dot when the agent did not say. */
export function StatusMark({ status }: { status?: string }) {
	const mark = status ? STATUS_MARK[status] : undefined;
	return (
		<span
			aria-label={mark?.label}
			role={mark ? "img" : undefined}
			className={cn("w-3.5 shrink-0 text-center font-mono text-caption", mark?.className ?? "text-passive")}
		>
			{mark?.letter ?? "·"}
		</span>
	);
}

/** +/− for a file or a turn, leaving out a side with nothing on it (after the main app's ChangeCounts). */
export function ChangeCounts({ additions, deletions }: { additions?: number; deletions?: number }) {
	if (!additions && !deletions) return null;
	return (
		<span className="inline-flex shrink-0 gap-1 font-mono text-caption tabular-nums">
			{additions ? <span className="text-success">+{additions}</span> : null}
			{deletions ? <span className="text-error">−{deletions}</span> : null}
		</span>
	);
}
