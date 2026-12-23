import { useEffect, useMemo, useState } from "react";
import { CircleAlert, LoaderCircle } from "lucide-react";
import { cn } from "@/lib/utils";
import { api } from "../lib/api";
import { scopeLabel, type DiffTab } from "../lib/chat-tabs";
import { diffEdits, type DiffedEdit } from "../lib/diffed-edit";
import { feedTime } from "../lib/inspector";
import { fileChangeEdits, gitErrorText, unchangedNote } from "../lib/workspace-git";
import { countChanges } from "../lib/line-diff";
import { ChangeCounts } from "./ChangeMarks";
import { DiffLines, DiffNote } from "./DiffLines";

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
	const [data, setData] = useState<DiffedEdit[] | null>(null);
	const [error, setError] = useState<string | null>(null);

	useEffect(() => {
		let current = true;
		const load = async () => {
			if (tab.uncommitted) {
				const res = await api.getWorkspaceFile(sessionId, tab.path);
				return res.ok ? { edits: fileChangeEdits(res.data) } : { error: gitErrorText(res.error) };
			}
			const res = await api.getFileDiff(sessionId, tab.path, tab.turnId);
			return res.ok ? { edits: res.data.edits } : { error: res.error.message };
		};
		void load().then((res) => {
			if (!current) return;
			const edits = res.edits;
			if (edits) setData((previous) => diffEdits(edits, tab.path, previous ?? []));
			setError(res.error ?? null);
		});
		return () => {
			current = false;
		};
	}, [sessionId, tab.path, tab.turnId, tab.uncommitted, refreshKey]);

	const edits = useMemo(() => data ?? [], [data]);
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
					<DiffNote>
						<span role="alert" className="flex items-center gap-2 text-destructive">
							<CircleAlert aria-hidden size={14} className="shrink-0" />
							{error}
						</span>
					</DiffNote>
				) : !data ? (
					<DiffNote>
						<span role="status" className="flex items-center gap-2">
							<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
							Loading the diff
						</span>
					</DiffNote>
				) : edits.length === 0 ? (
					<DiffNote>{tab.uncommitted ? "This file has no uncommitted changes." : "No edits to this file were recorded."}</DiffNote>
				) : (
					<div className="w-max min-w-full pb-6 font-mono text-caption leading-5">
						{edits.map((diff, i) => (
							<EditHunk key={`${diff.edit.activityId}:${i}`} diff={diff} index={i} count={edits.length} uncommitted={tab.uncommitted} />
						))}
					</div>
				)}
			</div>
		</div>
	);
}

function EditHunk({ diff, index, count, uncommitted = false }: { diff: DiffedEdit; index: number; count: number; uncommitted?: boolean }) {
	const { edit, lines } = diff;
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
			<DiffLines
				diff={diff}
				numbers={numbers}
				omittedNote={uncommitted ? "This file is binary or too large to show." : "The text of this edit was not kept (it was too large, or the agent did not report it)."}
				unchangedNote={uncommitted || edit.oldText !== edit.newText ? unchangedNote(edit) : "This edit left the text as it was."}
			/>
		</section>
	);
}
