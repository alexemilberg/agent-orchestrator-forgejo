import { useEffect, useRef, useState, type RefObject } from "react";
import { ChevronDown, ChevronRight, CircleAlert, LoaderCircle } from "lucide-react";
import { cn } from "@/lib/utils";
import type { GitCommitDetail, GitFile } from "../../shared/bridge";
import { api } from "../lib/api";
import type { CommitTab } from "../lib/chat-tabs";
import { diffEdit, type DiffedEdit } from "../lib/diffed-edit";
import { feedTime } from "../lib/inspector";
import { fileChangeEdits, gitErrorText, shortSha, unchangedNote } from "../lib/workspace-git";
import { ChangeCounts, StatusMark } from "./ChangeMarks";
import { DiffLines, DiffNote } from "./DiffLines";
import { FilePath } from "./FilePath";

/** A file with more changed lines than this starts closed, so a lockfile does not bury the rest. */
const LARGE_CHANGE = 1000;

/**
 * A commit tab's panel. Once shown it stays mounted, hidden, while another tab
 * is selected, so its place, folded files and loaded diffs survive.
 */
export function CommitPanel({ sessionId, tab, active }: { sessionId: string; tab: CommitTab; active: boolean }) {
	// Tabs kept from an earlier visit to the chat load only when they are selected.
	const [shown, setShown] = useState(active);
	if (active && !shown) setShown(true);
	if (!active && !shown) return null;
	return (
		<div
			role="tabpanel"
			aria-label={`Commit ${shortSha(tab.commit.sha)}`}
			inert={!active}
			className={cn("absolute inset-0 z-10 flex flex-col bg-background", !active && "invisible")}
		>
			<CommitDiffView sessionId={sessionId} tab={tab} />
		</div>
	);
}

/**
 * A commit's tab: its message, then each file's diff under its own sticky
 * header. A file's text loads as it nears the view, so a commit with hundreds
 * of files opens at once. A commit never changes, so nothing loads again.
 */
function CommitDiffView({ sessionId, tab }: { sessionId: string; tab: CommitTab }) {
	const { sha, subject } = tab.commit;
	const [data, setData] = useState<GitCommitDetail | null>(null);
	const [error, setError] = useState<string | null>(null);
	const scroller = useRef<HTMLDivElement>(null);

	useEffect(() => {
		let current = true;
		void api.getWorkspaceCommit(sessionId, sha).then((res) => {
			if (!current) return;
			if (res.ok) setData(res.data);
			setError(res.ok ? null : gitErrorText(res.error));
		});
		return () => {
			current = false;
		};
	}, [sessionId, sha]);

	return (
		<div className="flex min-h-0 flex-1 flex-col">
			<div className="flex h-8 shrink-0 items-center gap-3 border-b border-border px-3 text-label text-muted-foreground">
				<span className="shrink-0 font-mono text-caption" title={sha}>
					{shortSha(sha)}
				</span>
				<span className="min-w-0 flex-1 truncate text-foreground" title={subject}>
					{subject}
				</span>
				{data ? <span className="shrink-0">{`${data.filesTotal} ${data.filesTotal === 1 ? "file" : "files"}`}</span> : null}
				<ChangeCounts additions={data?.additions} deletions={data?.deletions} />
			</div>
			<div ref={scroller} className="min-h-0 flex-1 overflow-auto">
				{error ? (
					<LoadError message={error} />
				) : !data ? (
					<Loading label="Loading the commit" />
				) : (
					<>
						<div className="sticky left-0 flex flex-col gap-2 px-4 py-3 text-label text-muted-foreground">
							<span>{`${data.author}, ${feedTime(data.at)}`}</span>
							{data.body ? <p className="m-0 max-w-[80ch] whitespace-pre-wrap break-words text-foreground">{data.body}</p> : null}
							{data.merge ? <span>A merge commit, compared with its first parent.</span> : null}
						</div>
						{data.files.length === 0 ? <DiffNote>This commit changed no files.</DiffNote> : null}
						<div className="w-max min-w-full pb-6 font-mono text-caption leading-5">
							{data.files.map((file) => (
								<CommitFile key={file.path} sessionId={sessionId} sha={sha} file={file} scroller={scroller} />
							))}
						</div>
						{data.filesTotal > data.files.length ? <DiffNote>{`and ${data.filesTotal - data.files.length} more files`}</DiffNote> : null}
					</>
				)}
			</div>
		</div>
	);
}

function CommitFile({ sessionId, sha, file, scroller }: { sessionId: string; sha: string; file: GitFile; scroller: RefObject<HTMLDivElement | null> }) {
	const changed = (file.additions ?? 0) + (file.deletions ?? 0);
	const [open, setOpen] = useState(changed <= LARGE_CHANGE);
	const [near, setNear] = useState(false);
	const [diff, setDiff] = useState<DiffedEdit | null>(null);
	const [error, setError] = useState<string | null>(null);
	const section = useRef<HTMLElement>(null);

	useEffect(() => {
		if (near || !section.current) return;
		const observer = new IntersectionObserver((entries) => entries.some((e) => e.isIntersecting) && setNear(true), { root: scroller.current, rootMargin: "600px 0px" });
		observer.observe(section.current);
		return () => observer.disconnect();
	}, [near, scroller]);

	useEffect(() => {
		if (!open || !near || diff) return;
		let current = true;
		void api.getWorkspaceCommitFile(sessionId, sha, file.path).then((res) => {
			if (!current) return;
			const edit = res.ok ? fileChangeEdits(res.data)[0] : undefined;
			if (edit) setDiff(diffEdit(edit, file.path));
			setError(res.ok ? (edit ? null : "This commit did not change the file.") : gitErrorText(res.error));
		});
		return () => {
			current = false;
		};
	}, [open, near, diff, sessionId, sha, file.path]);

	const Chevron = open ? ChevronDown : ChevronRight;
	const title = file.oldPath ? `${file.oldPath} → ${file.path}` : file.path;
	return (
		<section ref={section} aria-label={file.path}>
			<div className="sticky top-0 z-10 border-y border-border bg-card font-sans text-label">
				{/* Pinned to the left edge however far the lines scroll sideways. */}
				<button
					type="button"
					aria-expanded={open}
					title={title}
					onClick={() => setOpen((o) => !o)}
					className="sticky left-0 flex h-7 max-w-full items-center gap-2 rounded-md px-3 text-left text-foreground outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
				>
					<Chevron aria-hidden size={14} className="shrink-0 text-muted-foreground" />
					<StatusMark status={file.status} />
					<FilePath path={file.path} />
					<ChangeCounts additions={file.additions} deletions={file.deletions} />
				</button>
			</div>
			{!open ? null : error ? (
				<LoadError message={error} />
			) : diff ? (
				<DiffLines diff={diff} numbers omittedNote="This file is binary or too large to show." unchangedNote={unchangedNote(diff.edit)} />
			) : (
				// About as tall as the diff will be, so the files below stay out of view until they are scrolled to.
				<div style={{ minHeight: (changed + 6) * 20 }}>
					<Loading label="Loading the diff" />
				</div>
			)}
		</section>
	);
}

function Loading({ label }: { label: string }) {
	return (
		<DiffNote>
			<span role="status" className="flex items-center gap-2">
				<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
				{label}
			</span>
		</DiffNote>
	);
}

function LoadError({ message }: { message: string }) {
	return (
		<DiffNote>
			<span role="alert" className="flex items-center gap-2 text-destructive">
				<CircleAlert aria-hidden size={14} className="shrink-0" />
				{message}
			</span>
		</DiffNote>
	);
}
