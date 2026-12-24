/**
 * The tabs of a chat's center column: the conversation, always first, then a
 * tab per file diff opened from a "Files changed" list, or per commit opened
 * from the Changes view. Pure, so the rules
 * are testable; `ChatPage` keeps one state per chat.
 */

export const CHAT_TAB = "chat";

export interface DiffTab {
	key: string;
	/** As the list had it (absolute from a turn, relative to the worktree from the rail); the daemon matches either. */
	path: string;
	/** Relative to the worktree where it is inside it. */
	display: string;
	/** Only this turn's edits; absent for every edit in the chat. */
	turnId?: string;
	/** 1-based, for the label. */
	turnNumber?: number;
	/** What git says is uncommitted, rather than the edits the agent made. */
	uncommitted?: boolean;
}

/** Everything one commit changed. */
export interface CommitTab {
	key: string;
	commit: { sha: string; subject: string };
}

export interface ChatTabs {
	tabs: (DiffTab | CommitTab)[];
	/** `CHAT_TAB` or another tab's key. */
	active: string;
}

export const NO_TABS: ChatTabs = { tabs: [], active: CHAT_TAB };

export function diffTabKey(display: string, turnId?: string, uncommitted = false): string {
	return `${uncommitted ? "git" : (turnId ?? "*")}\u0000${display}`;
}

/** Opens a file's diff, or selects its tab when it is already open. */
export function openDiff(state: ChatTabs, file: Omit<DiffTab, "key">): ChatTabs {
	const key = diffTabKey(file.display, file.turnId, file.uncommitted);
	if (state.tabs.some((t) => t.key === key)) return { ...state, active: key };
	return { tabs: [...state.tabs, { ...file, key }], active: key };
}

/** Opens a commit's diff, or selects its tab when it is already open. */
export function openCommit(state: ChatTabs, { sha, subject }: CommitTab["commit"]): ChatTabs {
	const key = `commit\u0000${sha}`;
	if (state.tabs.some((t) => t.key === key)) return { ...state, active: key };
	return { tabs: [...state.tabs, { key, commit: { sha, subject } }], active: key };
}

/** Another open tab shows a file of the same name, so this one has to say which it is. */
export function isAmbiguous(state: ChatTabs, tab: DiffTab): boolean {
	return state.tabs.some((other) => other.key !== tab.key && "display" in other && fileName(other.display) === fileName(tab.display));
}

/** Closes a tab. Closing the selected one selects its left neighbour (the chat for the first). */
export function closeTab(state: ChatTabs, key: string): ChatTabs {
	const at = state.tabs.findIndex((t) => t.key === key);
	if (at < 0) return state;
	const tabs = state.tabs.filter((t) => t.key !== key);
	if (state.active !== key) return { ...state, tabs };
	return { tabs, active: at > 0 ? tabs[at - 1]!.key : CHAT_TAB };
}

export function selectTab(state: ChatTabs, key: string): ChatTabs {
	if (key !== CHAT_TAB && !state.tabs.some((t) => t.key === key)) return state;
	return state.active === key ? state : { ...state, active: key };
}

/** The file's name. */
export function fileName(path: string): string {
	return path.slice(path.lastIndexOf("/") + 1) || path;
}

/** What a diff tab says about its scope, e.g. "turn 3", "all turns" or "uncommitted". */
export function scopeLabel(tab: Pick<DiffTab, "turnId" | "turnNumber" | "uncommitted">): string {
	if (tab.uncommitted) return "uncommitted";
	if (!tab.turnId) return "all turns";
	return tab.turnNumber ? `turn ${tab.turnNumber}` : "one turn";
}
