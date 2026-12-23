/** Edits diffed and highlighted, ready for DiffLines to draw. */

import type { ElementContent } from "hast";
import type { FileEdit } from "../../shared/bridge";
import { highlightLines, languageForPath } from "./diff-highlight";
import { diffLines, type DiffLine } from "./line-diff";

/** An edit's highlighted lines on each side; null where the text stays plain. */
export type Highlighted = { old: ElementContent[][] | null; new: ElementContent[][] | null };

/** An edit ready to draw. `lines` is null when its text was omitted. */
export interface DiffedEdit {
	edit: FileEdit;
	lines: DiffLine[] | null;
	code: Highlighted;
}

/** Diffs and highlights an edit to the file at `path`. */
export function diffEdit(edit: FileEdit, path: string): DiffedEdit {
	const language = languageForPath(path);
	const lines = edit.omitted ? null : diffLines(edit.oldText ?? "", edit.newText ?? "");
	// Removed lines come from the old text and every other line from the new, so skip a side nothing shows.
	const code: Highlighted = {
		old: lines?.some((line) => line.kind === "del") ? highlightLines(edit.oldText ?? "", language) : null,
		new: lines?.some((line) => line.kind !== "same") ? highlightLines(edit.newText ?? "", language) : null,
	};
	return { edit, lines, code };
}

/** Diffs a file's edits, keeping those `previous` already has: a reload while the agent works then costs only what is new. */
export function diffEdits(edits: readonly FileEdit[], path: string, previous: readonly DiffedEdit[] = []): DiffedEdit[] {
	return edits.map((edit, i) => {
		const had = previous[i];
		const same =
			had !== undefined &&
			had.edit.activityId === edit.activityId &&
			had.edit.at === edit.at &&
			had.edit.status === edit.status &&
			had.edit.omitted === edit.omitted &&
			had.edit.oldText === edit.oldText &&
			had.edit.newText === edit.newText;
		return same ? had : diffEdit(edit, path);
	});
}
