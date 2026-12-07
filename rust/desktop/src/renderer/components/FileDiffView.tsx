import { useEffect, useMemo, useState } from "react";
import { CircleAlert, LoaderCircle } from "lucide-react";
import { cn } from "@/lib/utils";
import type { FileDiffResponse, FileEdit } from "../../shared/bridge";
import { api } from "../lib/api";
import { scopeLabel, type DiffTab } from "../lib/chat-tabs";
import { feedTime } from "../lib/inspector";
import { countChanges, diffLines, withContext, type DiffLine } from "../lib/line-diff";
import { ChangeCounts } from "./TurnFiles";

const STATUS_WORD: Record<string, string> = { added: "Created", deleted: "Deleted", modified: "Edited" };

/**
 * A file's diff tab: each edit the agent made to it, in order, for one turn
 * or the whole chat. An edit is often a snippet of the file (what the tool
 * replaced), not the whole file, so it shows as its own block.
 * `refreshKey` changes when the chat's edits do, to load them again.
 */
export function FileDiffView({ sessionId, tab, refreshKey }: { sessionId: string; tab: DiffTab; refreshKey: string }) {
	const [data, setData] = useState<FileDiffResponse | null>(null);
	const [error, setError] = useState<string | null>(null);

	useEffect(() => {
		let current = true;
		void api.getFileDiff(sessionId, tab.path, tab.turnId).then((res) => {
			if (!current) return;
			if (res.ok) {
				setData(res.data);
				setError(null);
			} else {
				setError(res.error.message);
			}
		});
		return () => {
			current = false;
		};
	}, [sessionId, tab.path, tab.turnId, refreshKey]);

	const edits = useMemo(() => (data?.edits ?? []).map((edit) => ({ edit, lines: edit.omitted ? null : diffLines(edit.oldText ?? "", edit.newText ?? "") })), [data]);
	const total = useMemo(
		() =>
			edits.reduce(
				(sum, { lines }) => {
					const c = lines ? countChanges(lines) : { additions: 0, deletions: 0 };
					return { additions: sum.additions + c.additions, deletions: sum.deletions + c.deletions };
				},
				{ additions: 0, deletions: 0 },
			),
		[edits],
	);

	return (
		<div className="min-h-0 flex-1 overflow-y-auto">
			<div className="mx-auto flex w-full max-w-[960px] flex-col gap-3 px-6 py-6">
				<div className="flex flex-col gap-1">
					<h2 className="m-0 min-w-0 font-mono text-control font-medium break-all">{tab.display}</h2>
					<div className="flex items-center gap-2 text-label text-muted-foreground">
						<span>
							{data ? `${edits.length} ${edits.length === 1 ? "edit" : "edits"}, ${scopeLabel(tab)}` : `Edits in ${scopeLabel(tab)}`}
						</span>
						<ChangeCounts additions={total.additions} deletions={total.deletions} />
					</div>
				</div>
				{error ? (
					<div role="alert" className="flex items-start gap-2 rounded-md bg-card px-3 py-2.5 text-body">
						<CircleAlert aria-hidden size={16} className="mt-0.5 shrink-0 text-destructive" />
						<span>{error}</span>
					</div>
				) : null}
				{!data && !error ? (
					<div role="status" className="flex items-center gap-2 text-label text-muted-foreground">
						<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
						Loading the diff
					</div>
				) : null}
				{data && edits.length === 0 ? <p className="m-0 text-label text-muted-foreground">No edits to this file were recorded.</p> : null}
				{edits.map(({ edit, lines }, i) => (
					<EditBlock key={`${edit.activityId}:${i}`} edit={edit} lines={lines} index={i} count={edits.length} />
				))}
			</div>
		</div>
	);
}

function EditBlock({ edit, lines, index, count }: { edit: FileEdit; lines: DiffLine[] | null; index: number; count: number }) {
	const rows = lines ? withContext(lines) : null;
	const counts = lines ? countChanges(lines) : null;
	return (
		<section aria-label={`Edit ${index + 1} of ${count}`} className="flex flex-col overflow-hidden rounded-lg bg-card">
			<div className="flex h-8 shrink-0 items-center gap-2 px-3 text-label text-muted-foreground">
				<span className="text-foreground">{STATUS_WORD[edit.status] ?? "Edited"}</span>
				{count > 1 ? <span className="tabular-nums">{`${index + 1} of ${count}`}</span> : null}
				<span className="font-mono text-caption tabular-nums text-passive">{feedTime(edit.at)}</span>
				<span className="flex-1" />
				{counts ? <ChangeCounts additions={counts.additions} deletions={counts.deletions} /> : null}
			</div>
			{rows === null ? (
				<p className="m-0 px-3 pb-3 text-label text-passive">The text of this edit was not kept (it was too large, or the agent did not report it).</p>
			) : rows.length === 0 ? (
				<p className="m-0 px-3 pb-3 text-label text-passive">This edit left the text as it was.</p>
			) : (
				<div className="overflow-x-auto border-t border-border">
					<div className="inline-block min-w-full py-1 font-mono text-caption leading-5">
						{rows.map((row, i) =>
							row.kind === "gap" ? (
								<div key={i} className="px-3 text-passive select-none">
									⋯ {row.count} unchanged {row.count === 1 ? "line" : "lines"}
								</div>
							) : (
								<div
									key={i}
									className={cn(
										"flex pr-3",
										row.kind === "add" && "bg-success/10",
										row.kind === "del" && "bg-error/10",
									)}
								>
									<span
										aria-label={row.kind === "add" ? "Added" : row.kind === "del" ? "Removed" : undefined}
										className={cn(
											"w-7 shrink-0 text-center select-none",
											row.kind === "add" ? "text-success" : row.kind === "del" ? "text-error" : "text-passive",
										)}
									>
										{row.kind === "add" ? "+" : row.kind === "del" ? "−" : " "}
									</span>
									<span className="whitespace-pre">{row.text || " "}</span>
								</div>
							),
						)}
					</div>
				</div>
			)}
		</section>
	);
}
