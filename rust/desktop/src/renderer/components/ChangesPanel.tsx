import { useEffect, useState } from "react";
import { CircleAlert, LoaderCircle } from "lucide-react";
import type { GitCommit, SessionView, WorkspaceGit } from "../../shared/bridge";
import { useCoalescedLoader } from "../hooks";
import { api } from "../lib/api";
import { baseLabel, gitErrorText, shortSha } from "../lib/workspace-git";
import { feedTime } from "../lib/inspector";
import type { InspectorSection } from "../lib/inspector-prefs";
import { ChangeCounts, StatusMark } from "./ChangeMarks";
import { FilePath } from "./FilePath";
import { PullRequests } from "./PullRequests";
import { Empty, Section } from "./RailSection";

interface ChangesProps {
	session: SessionView;
	/** False while the rail is hidden: git and the code hosts are left alone until it shows. */
	active: boolean;
	refreshKey: string;
	sections: Record<InspectorSection, boolean>;
	onToggleSection: (section: InspectorSection) => void;
	/** Opens the file's uncommitted diff across the chat. */
	onOpenFile: (path: string) => void;
	/** Opens everything the commit changed across the chat. */
	onOpenCommit: (commit: GitCommit) => void;
}

/** The rail's Changes view: the chat's pull requests, which outlive its worktree, then what git says. */
export function ChangesPanel(props: ChangesProps) {
	const { session, active, refreshKey, sections, onToggleSection } = props;
	return (
		<>
			<PullRequests sessionId={session.id} active={active} refreshKey={refreshKey} open={sections.pulls} onToggle={() => onToggleSection("pulls")} />
			<GitChanges {...props} />
		</>
	);
}

/**
 * Read from git rather than from the agent's edits: the worktree's uncommitted
 * files (as `git status`), and the commits its base branch does not have,
 * which is what a pull request would list. Asked again when `refreshKey`
 * changes and when the window gets focus back, since the user may have used
 * git elsewhere.
 */
function GitChanges({ session, active, refreshKey, sections, onToggleSection, onOpenFile, onOpenCommit }: ChangesProps) {
	const [data, setData] = useState<WorkspaceGit | null>(null);
	const [error, setError] = useState<string | null>(null);
	const refresh = useCoalescedLoader(async () => {
		const res = await api.getWorkspaceGit(session.id);
		if (res.ok) {
			setData(res.data);
			setError(null);
		} else {
			setData(null);
			setError(gitErrorText(res.error));
		}
	}, 1000);
	const workspaceState = session.workspace?.state;
	useEffect(() => {
		if (active) refresh();
	}, [active, refresh, refreshKey, workspaceState]);
	useEffect(() => {
		if (!active) return;
		window.addEventListener("focus", refresh);
		return () => window.removeEventListener("focus", refresh);
	}, [active, refresh]);

	if (error) {
		return (
			<p role="status" className="m-0 flex items-start gap-2 px-4 py-1.5 text-label text-muted-foreground">
				<CircleAlert aria-hidden size={14} className="mt-px shrink-0" />
				<span className="min-w-0 break-words">{error}</span>
			</p>
		);
	}
	if (!data) {
		return (
			<p role="status" className="m-0 flex items-center gap-2 px-4 py-1.5 text-label text-muted-foreground">
				<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
				Reading git
			</p>
		);
	}

	const base = baseLabel(data.base);
	return (
		<>
			<Section title="Uncommitted" meta={data.filesTotal ? String(data.filesTotal) : undefined} open={sections.uncommitted} onToggle={() => onToggleSection("uncommitted")}>
				{data.files.length === 0 ? (
					<Empty>Everything is committed.</Empty>
				) : (
					<ul className="m-0 flex list-none flex-col p-0">
						{data.files.map((file) => (
							<li key={file.path} title={`${file.oldPath ? `${file.oldPath} → ` : ""}${file.path}: show the diff`}>
								<button
									type="button"
									onClick={() => onOpenFile(file.path)}
									className="flex h-7 w-full items-center gap-2 rounded-md px-1.5 text-left text-label outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring"
								>
									<StatusMark status={file.status} />
									<FilePath path={file.path} />
									<ChangeCounts additions={file.additions} deletions={file.deletions} />
								</button>
							</li>
						))}
					</ul>
				)}
				<More shown={data.files.length} total={data.filesTotal} />
			</Section>

			<Section title={base ? `Commits not on ${base}` : "Commits"} meta={data.commitsTotal ? String(data.commitsTotal) : undefined} open={sections.commits} onToggle={() => onToggleSection("commits")}>
				{!base ? (
					<Empty>There is no base branch to compare with.</Empty>
				) : data.commits.length === 0 ? (
					<Empty>No commits yet. A pull request would be empty.</Empty>
				) : (
					<ul className="m-0 flex list-none flex-col p-0">
						{data.commits.map((commit) => (
							<CommitRow key={commit.sha} commit={commit} onOpen={() => onOpenCommit(commit)} />
						))}
					</ul>
				)}
				<More shown={data.commits.length} total={data.commitsTotal} />
			</Section>
		</>
	);
}

function CommitRow({ commit, onOpen }: { commit: GitCommit; onOpen: () => void }) {
	return (
		<li title={`${commit.subject}\n${commit.author}, ${feedTime(commit.at)}\n${commit.sha}\nShow the diff`}>
			<button
				type="button"
				onClick={onOpen}
				className="flex w-full flex-col gap-0.5 rounded-md px-1.5 py-1 text-left text-label outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring"
			>
				<span className="w-full truncate">{commit.subject}</span>
				<span className="flex w-full items-center gap-2 font-mono text-caption tabular-nums text-passive">
					<span>{shortSha(commit.sha)}</span>
					<span className="min-w-0 flex-1 truncate">{feedTime(commit.at)}</span>
					<ChangeCounts additions={commit.additions} deletions={commit.deletions} />
				</span>
			</button>
		</li>
	);
}

function More({ shown, total }: { shown: number; total: number }) {
	return total > shown ? <p className="m-0 px-1.5 pt-1 text-label text-passive">{`and ${total - shown} more`}</p> : null;
}
