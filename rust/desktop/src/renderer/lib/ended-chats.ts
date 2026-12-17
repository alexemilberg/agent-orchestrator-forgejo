import type { SessionView } from "../../shared/bridge";

/**
 * The chats the sidebar lists: ended ones are hidden, except the one on
 * screen, so ending a chat does not pull its row out from under the pointer.
 * The project page still lists every ended chat.
 */
export function sidebarChats(sessions: SessionView[], selectedId: string | null): SessionView[] {
	return sessions.filter((s) => !s.isTerminated || s.id === selectedId);
}

/** A project's chats split into those still open and those that have ended, each in the given order. */
export function splitEnded(sessions: SessionView[]): { open: SessionView[]; ended: SessionView[] } {
	const open: SessionView[] = [];
	const ended: SessionView[] = [];
	for (const s of sessions) (s.isTerminated ? ended : open).push(s);
	return { open, ended };
}
