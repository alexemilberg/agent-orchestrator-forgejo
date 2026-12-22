import { useEffect, useMemo, useState, type ReactNode } from "react";
import { CircleAlert, LoaderCircle } from "lucide-react";
import { cn } from "@/lib/utils";
import type { FileEdit } from "../../shared/bridge";
import { api } from "../lib/api";
import { scopeLabel, type DiffTab } from "../lib/chat-tabs";
import { feedTime } from "../lib/inspector";
import { gitErrorText, uncommittedEdits } from "../lib/workspace-git";
import { countChanges, diffLines, withContext, type DiffLine } from "../lib/line-diff";
import { ChangeCounts } from "./ChangeMarks";

const STATUS_WORD: Record<string, string> = { added: "Created", deleted: "Deleted", modified: "Edited" };

/**
 * A file's diff tab, as a read-only editor filling the column: a breadcrumb
 * bar, then each edit the agent made to the file, in order, for one turn or
 * the whole chat, under its own sticky header. An edit is often a snippet of
 * the file (what the tool replaced), so only an edit that holds the whole
 * file (created or deleted) shows line numbers.
 * An uncommitted diff is git's instead: the whole file at HEAD against now.
 * `refreshKey` changes when the chat's edits do, to load them again.
 */
export function FileDiffView({ sessionId, tab, refreshKey }: { sessionId: string; tab: DiffTab; refreshKey: string }) {
	const [data, setData] = useState<FileEdit[] | null>(null);
	const [error, setError] = useState<string | null>(null);

	useEffect(() => {
		let current = true;
		const load = async () => {
			if (tab.uncommitted) {
				const res = await api.getWorkspaceFile(sessionId, tab.path);
				return res.ok ? { edits: uncommittedEdits(res.data) } : { error: gitErrorText(res.error) };
			}
			const res = await api.getFileDiff(sessionId, tab.path, tab.turnId);
			return res.ok ? { edits: res.data.edits } : { error: res.error.message };
		};
		void load().then((res) => {
			if (!current) return;
			if (res.edits) setData(res.edits);
			setError(res.error ?? null);
		});
		return () => {
			current = false;
		};
	}, [sessionId, tab.path, tab.turnId, tab.uncommitted, refreshKey]);

	const edits = useMemo(() => (data ?? []).map((edit) => ({ edit, lines: edit.omitted ? null : diffLines(edit.oldText ?? "", edit.newText ?? "") })), [data]);
	const total = useMemo(() => {
		const all = edits.flatMap(({ lines }) => lines ?? []);
		return countChanges(all);
	}, [edits]);

	const cut = tab.display.lastIndexOf("/");
	const dir = cut >= 0 ? tab.display.slice(0, cut + 1) : "";
	const name = cut >= 0 ? tab.display.slice(cut + 1) : tab.display;

	return (
		<div className="flex min-h-0 flex-1 flex-col">
			<div className="flex h-8 shrink-0 items-center gap-3 border-b border-border px-3 text-label text-muted-foreground">
				<span className="flex min-w-0 flex-1 font-mono text-caption" title={tab.display}>
					{dir ? <span className="min-w-0 truncate text-passive [direction:rtl]">{`‎${dir}‎`}</span> : null}
					<span className="max-w-full shrink-0 truncate text-foreground">{name}</span>
				</span>
				<span className="shrink-0">{data && !tab.uncommitted ? `${edits.length} ${edits.length === 1 ? "edit" : "edits"} · ${scopeLabel(tab)}` : scopeLabel(tab)}</span>
				<ChangeCounts additions={total.additions} deletions={total.deletions} />
			</div>
			<div className="min-h-0 flex-1 overflow-auto">
				{error ? (
					<Note>
						<span role="alert" className="flex items-center gap-2 text-destructive">
							<CircleAlert aria-hidden size={14} className="shrink-0" />
							{error}
						</span>
					</Note>
				) : !data ? (
					<Note>
						<span role="status" className="flex items-center gap-2">
							<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
							Loading the diff
						</span>
					</Note>
				) : edits.length === 0 ? (
					<Note>{tab.uncommitted ? "This file has no uncommitted changes." : "No edits to this file were recorded."}</Note>
				) : (
					<div className="w-max min-w-full pb-6 font-mono text-caption leading-5">
						{edits.map(({ edit, lines }, i) => (
							<EditHunk key={`${edit.activityId}:${i}`} edit={edit} lines={lines} index={i} count={edits.length} uncommitted={tab.uncommitted} />
						))}
					</div>
				)}
			</div>
		</div>
	);
}

function Note({ children }: { children: ReactNode }) {
	return <div className="px-4 py-3 text-label text-muted-foreground">{children}</div>;
}

function EditHunk({ edit, lines, index, count, uncommitted = false }: { edit: FileEdit; lines: DiffLine[] | null; index: number; count: number; uncommitted?: boolean }) {
	const rows = lines ? withContext(lines) : null;
	const counts = lines ? countChanges(lines) : null;
	// Of the agent's edits, only a created or deleted file's text is the whole file, so only its numbers are the file's.
	const numbers = uncommitted || edit.status === "added" || edit.status === "deleted";
	return (
		<section aria-label={`Edit ${index + 1} of ${count}`}>
			<div className={cn("sticky top-0 z-10 flex h-7 items-center border-b border-border bg-card font-sans text-label text-muted-foreground", index > 0 && "border-t")}>
				{/* Pinned to the left edge however far the lines scroll sideways. */}
				<div className="sticky left-0 flex items-center gap-2 px-3">
					<span className="text-foreground">{STATUS_WORD[edit.status] ?? "Edited"}</span>
					{count > 1 ? <span className="tabular-nums">{`${index + 1} of ${count}`}</span> : null}
					{uncommitted ? null : <span className="font-mono text-caption tabular-nums text-passive">{feedTime(edit.at)}</span>}
					{counts ? <ChangeCounts additions={counts.additions} deletions={counts.deletions} /> : null}
				</div>
			</div>
			{rows === null ? (
				<Note>{uncommitted ? "This file is binary or too large to show." : "The text of this edit was not kept (it was too large, or the agent did not report it)."}</Note>
			) : rows.length === 0 ? (
				<Note>{uncommitted ? "The text is the same: only the file's name or mode changed." : "This edit left the text as it was."}</Note>
			) : (
				<div className="py-1">
					{rows.map((row, i) =>
						row.kind === "gap" ? (
							<div key={i} className="flex bg-card/50 text-passive select-none">
								<span className="w-12 shrink-0" />
								<span className="px-2">{`⋯ ${row.count} unchanged ${row.count === 1 ? "line" : "lines"}`}</span>
							</div>
						) : (
							<div key={i} className={cn("flex pr-6", row.kind === "add" && "bg-success/10", row.kind === "del" && "bg-error/10")}>
								<span className="w-12 shrink-0 pr-2 text-right tabular-nums text-passive select-none">
									{numbers ? (row.kind === "del" ? row.oldNo : row.newNo) : ""}
								</span>
								<span
									aria-label={row.kind === "add" ? "Added" : row.kind === "del" ? "Removed" : undefined}
									className={cn(
										"w-5 shrink-0 text-center select-none",
										row.kind === "add" ? "text-success" : row.kind === "del" ? "text-error" : "text-passive",
									)}
								>
									{row.kind === "add" ? "+" : row.kind === "del" ? "−" : ""}
								</span>
								<span className="whitespace-pre">{row.text || " "}</span>
							</div>
						),
					)}
				</div>
			)}
		</section>
	);
}
