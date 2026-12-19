// "Open in": the apps a chat's worktree can open in (editors, the file
// manager, terminals). The main process finds them (src/main/open-in.ts);
// install paths never reach the renderer, only an id, a name and an icon.

export type OpenTargetKind = "editor" | "file_manager" | "terminal";

export interface OpenTarget {
	/** Stable id, e.g. `vscode`, `file-manager`, `windows-terminal`. */
	id: string;
	name: string;
	kind: OpenTargetKind;
	/** The app's own icon as a PNG data URL, when one could be read. */
	iconDataUrl?: string;
	/** An editor that runs inside a terminal (Neovim, Vim, Helix). */
	inTerminal?: boolean;
	/** A terminal that can run a terminal editor. */
	runsEditors?: boolean;
}

export interface OpenTargets {
	/** Editors first, then the file manager, then terminals. */
	targets: OpenTarget[];
	/** The app the worktree opened in last; the button's default. */
	preferredId: string | null;
	/** The terminal terminal editors open in, when one can. */
	terminalId: string | null;
}

export type OpenInResult = { ok: true; target: OpenTarget } | { ok: false; message: string };

/** What the renderer may ask to open: a session id and, optionally, a target id. */
export function validateOpenInRequest(raw: unknown): { ok: true; sessionId: string; targetId?: string } | { ok: false; reason: string } {
	if (!raw || typeof raw !== "object") return { ok: false, reason: "request is required" };
	const { sessionId, targetId } = raw as Record<string, unknown>;
	// Qualified (`<daemonId>:<id>`, shared/daemon-ids.ts): the main process opens only this computer's daemon's worktrees.
	if (typeof sessionId !== "string" || !/^[\w-]{1,64}:[\w.-]{1,200}$/.test(sessionId)) return { ok: false, reason: "session id is invalid" };
	if (targetId === undefined) return { ok: true, sessionId };
	if (typeof targetId !== "string" || !/^[a-z0-9-]{1,64}$/.test(targetId)) return { ok: false, reason: "target id is invalid" };
	return { ok: true, sessionId, targetId };
}

/** An app id the renderer may pick in Settings (the default app, the terminal editors' terminal). */
export function validateTargetId(raw: unknown): string | null {
	return typeof raw === "string" && /^[a-z0-9-]{1,64}$/.test(raw) ? raw : null;
}

/** The button's app: the remembered one while it is still installed, else the first editor, else the file manager. */
export function preferredTarget(state: OpenTargets | null): OpenTarget | undefined {
	if (!state) return undefined;
	return (
		state.targets.find((t) => t.id === state.preferredId) ??
		state.targets.find((t) => t.kind === "editor") ??
		state.targets.find((t) => t.kind === "file_manager") ??
		state.targets[0]
	);
}
