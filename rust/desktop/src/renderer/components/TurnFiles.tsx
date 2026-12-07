import { useId, useState } from "react";
import { ChevronDown, ChevronUp, FilePen } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { displayPath } from "../lib/inspector";
import type { TurnFile } from "../lib/timeline";
import { FilePath } from "./FilePath";

/** Files listed before "Show all"; the rest open in place. */
export const TURN_FILES_SHOWN = 4;

const STATUS_MARK: Record<string, { letter: string; label: string; className: string }> = {
	added: { letter: "A", label: "Added", className: "text-success" },
	modified: { letter: "M", label: "Modified", className: "text-status-in-review" },
	deleted: { letter: "D", label: "Deleted", className: "text-error" },
	renamed: { letter: "R", label: "Renamed", className: "text-status-merged" },
};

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

/**
 * What a finished turn changed: the first {@link TURN_FILES_SHOWN} files, and
 * the rest behind "Show all". Paths inside the chat's worktree are relative to it.
 * Clicking a file opens its diff for this turn.
 */
export function TurnFiles({ files, root, onOpen }: { files: TurnFile[]; root: string | undefined; onOpen?: (file: TurnFile) => void }) {
	const [expanded, setExpanded] = useState(false);
	const listId = useId();
	const shown = expanded ? files : files.slice(0, TURN_FILES_SHOWN);
	const more = files.length - TURN_FILES_SHOWN;
	const additions = files.reduce((sum, f) => sum + (f.additions ?? 0), 0);
	const deletions = files.reduce((sum, f) => sum + (f.deletions ?? 0), 0);
	const title = `${files.length} ${files.length === 1 ? "file" : "files"} changed`;

	return (
		<section aria-label={title} className="flex flex-col rounded-lg bg-card p-1.5">
			<div className="flex h-7 items-center gap-2 px-1.5 text-label text-muted-foreground">
				<FilePen aria-hidden size={14} className="shrink-0" />
				<span className="min-w-0 flex-1 truncate">{title}</span>
				<ChangeCounts additions={additions} deletions={deletions} />
			</div>
			<ul id={listId} className="m-0 flex list-none flex-col p-0">
				{shown.map((file) => {
					const path = displayPath(file.path, root);
					const mark = file.status ? STATUS_MARK[file.status] : undefined;
					const row = (
						<>
							<span
								aria-label={mark?.label}
								role={mark ? "img" : undefined}
								className={cn("w-3.5 shrink-0 text-center font-mono text-caption", mark?.className ?? "text-passive")}
							>
								{mark?.letter ?? "·"}
							</span>
							<FilePath path={path} />
							<ChangeCounts additions={file.additions} deletions={file.deletions} />
						</>
					);
					const rowClass = "flex h-7 w-full items-center gap-2 rounded-md px-1.5 text-left text-label";
					return (
						<li key={file.path} title={onOpen ? `${path}: show the diff` : path}>
							{onOpen ? (
								<button
									type="button"
									onClick={() => onOpen(file)}
									className={cn(rowClass, "outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring")}
								>
									{row}
								</button>
							) : (
								<div className={rowClass}>{row}</div>
							)}
						</li>
					);
				})}
			</ul>
			{more > 0 ? (
				<Button
					variant="quiet"
					size="xs"
					className="mt-0.5 self-start"
					aria-expanded={expanded}
					aria-controls={listId}
					onClick={() => setExpanded((open) => !open)}
				>
					{expanded ? <ChevronUp className="size-3.5" /> : <ChevronDown className="size-3.5" />}
					{expanded ? "Show fewer" : `Show all ${files.length} files`}
				</Button>
			) : null}
		</section>
	);
}
