import type { SessionView } from "../../shared/bridge";

/** What to say after a chat ends, and the folder to open when it is still on disk. */
export interface WorktreeOutcome {
	message: string;
	folder?: string;
}

/**
 * The stored worktree result, as a sentence. A live chat has nothing to
 * report yet (preparing is the header status). A chat that ran in the project
 * folder has no worktree result.
 */
export function worktreeOutcome(session: SessionView): WorktreeOutcome | null {
	const workspace = session.workspace;
	if (!session.isTerminated || !workspace || workspace.kind !== "worktree") return null;
	if (workspace.state === "kept") {
		return {
			message: "The worktree was kept because it has uncommitted changes.",
			folder: workspace.path,
		};
	}
	if (workspace.state === "removed") {
		const branchKept = workspace.note === "The branch was kept";
		return {
			message: branchKept ? "The worktree was removed. The branch was kept." : "The worktree was removed.",
		};
	}
	return null;
}
