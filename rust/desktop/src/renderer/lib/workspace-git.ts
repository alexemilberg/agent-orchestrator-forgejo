import type { ApiErrorBody, FileEdit, WorkspaceFileChange, WorkspaceGit } from "../../shared/bridge";

/** Wording and shapes for the rail's Changes view and the uncommitted diff tab. */

/** The base as a reader names it: `origin/main`, `main`, or a short commit. */
export function baseLabel(base: WorkspaceGit["base"]): string | null {
	if (!base) return null;
	if (base.ref === "refs/remotes/origin/HEAD") return "the default branch";
	const name = base.ref.replace(/^refs\/(?:heads|remotes)\//, "");
	return name === base.ref ? base.sha.slice(0, 7) : name;
}

export function gitErrorText(error: ApiErrorBody): string {
	if (error.code === "ROUTE_NOT_FOUND") return "This chat's server runs an older orc that cannot show git changes. Update it to see them.";
	return error.message;
}

/** A file's uncommitted change as the diff view's one edit; none when it has no change. */
export function uncommittedEdits(change: WorkspaceFileChange): FileEdit[] {
	if (!change.status) return [];
	const { oldText, newText, omitted } = change;
	const status = omitted ? change.status : oldText === undefined ? "added" : newText === undefined ? "deleted" : "modified";
	return [{ activityId: "uncommitted", at: "", status, oldText, newText, omitted }];
}
