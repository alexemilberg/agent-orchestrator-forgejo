import type { ApiErrorBody, FileEdit, WorkspaceFileChange, WorkspaceGit } from "../../shared/bridge";

/** Wording and shapes for the rail's Changes view and the git diff tabs. */

/** The base as a reader names it: `origin/main`, `main`, or a short commit. */
export function baseLabel(base: WorkspaceGit["base"]): string | null {
	if (!base) return null;
	if (base.ref === "refs/remotes/origin/HEAD") return "the default branch";
	const name = base.ref.replace(/^refs\/(?:heads|remotes)\//, "");
	return name === base.ref ? shortSha(base.sha) : name;
}

export function shortSha(sha: string): string {
	return sha.slice(0, 7);
}

/** Why a file git calls changed has no changed lines to show. */
export function unchangedNote({ status, oldText, newText }: FileEdit): string {
	if (status === "added") return "The new file is empty.";
	if (status === "deleted") return "The deleted file was empty.";
	if (oldText !== newText) return "Only the line endings or the final newline differ.";
	return "The text is the same: only the file's name or mode changed.";
}

export function gitErrorText(error: ApiErrorBody): string {
	if (error.code === "ROUTE_NOT_FOUND") return "This chat's server runs an older orc that cannot show git changes. Update it to see them.";
	return error.message;
}

/** A file's change, uncommitted or in a commit, as the diff view's one edit; none when it has no change. */
export function fileChangeEdits(change: WorkspaceFileChange): FileEdit[] {
	if (!change.status) return [];
	const { oldText, newText, omitted } = change;
	const status = omitted ? change.status : oldText === undefined ? "added" : newText === undefined ? "deleted" : "modified";
	return [{ activityId: "git", at: "", status, oldText, newText, omitted }];
}
