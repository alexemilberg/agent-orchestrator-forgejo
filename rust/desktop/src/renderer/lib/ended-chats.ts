import type { SessionView } from "../../shared/bridge";

/** Marked done and settled: the agent is not working or asking (the daemon's `done` status). */
export function isDone(session: Pick<SessionView, "status">): boolean {
	return session.status === "done";
}

/**
 * The chats the sidebar lists: ended and done ones are hidden, except the one
 * on screen, so ending or finishing a chat does not pull its row out from
 * under the pointer. The project page still lists them.
 */
export function sidebarChats(sessions: SessionView[], selectedId: string | null): SessionView[] {
	return sessions.filter((s) => (!s.isTerminated && !isDone(s)) || s.id === selectedId);
}

/** A project's chats split into those still open, those marked done, and those that have ended, each in the given order. */
export function splitChats(sessions: SessionView[]): { open: SessionView[]; done: SessionView[]; ended: SessionView[] } {
	const open: SessionView[] = [];
	const done: SessionView[] = [];
	const ended: SessionView[] = [];
	for (const s of sessions) (s.isTerminated ? ended : isDone(s) ? done : open).push(s);
	return { open, done, ended };
}
