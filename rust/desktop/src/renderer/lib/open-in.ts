import type { SessionView } from "../../shared/bridge";
import type { OpenTarget } from "../../shared/open-in";

/** Why the chat's worktree cannot be opened, or null when it can. */
export function worktreeUnavailable(session: SessionView): string | null {
	const workspace = session.workspace;
	if (workspace?.state === "removed") return "The worktree was removed";
	if (workspace?.state === "preparing") return "The worktree is being prepared";
	if (!(session.workspacePath ?? workspace?.path)) return "This chat has no worktree yet";
	return null;
}

/** Editors, then the file manager, then terminals; empty groups dropped. */
export function openInGroups(targets: readonly OpenTarget[]): OpenTarget[][] {
	return (["editor", "file_manager", "terminal"] as const).map((kind) => targets.filter((t) => t.kind === kind)).filter((group) => group.length > 0);
}
