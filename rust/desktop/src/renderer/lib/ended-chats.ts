import type { SessionView } from "../../shared/bridge";

/** Settled and out of the sidebar: archived or marked done, and the agent is not working or asking (the daemon's `done` status). */
export function isDone(session: Pick<SessionView, "status">): boolean {
	return session.status === "done";
}

/** Marked done (its end is scheduled) or already ended: the chat is finished with. */
export function isFinished(session: Pick<SessionView, "isTerminated" | "endsAt">): boolean {
	return session.isTerminated || Boolean(session.endsAt);
}

/**
 * The chats the sidebar lists: ended, done and archived ones are hidden,
 * except the one on screen, so finishing a chat does not pull its row out
 * from under the pointer. The project page still lists them.
 */
export function sidebarChats(sessions: SessionView[], selectedId: string | null): SessionView[] {
	return sessions.filter((s) => (!s.isTerminated && !isDone(s)) || s.id === selectedId);
}

/**
 * A project's chats split into those still open, those archived, and those
 * done (marked done, or ended), each in the given order. A chat marked done
 * counts as done even while its agent is still busy.
 */
export function splitChats(sessions: SessionView[]): { open: SessionView[]; archived: SessionView[]; done: SessionView[] } {
	const open: SessionView[] = [];
	const archived: SessionView[] = [];
	const done: SessionView[] = [];
	for (const s of sessions) (isFinished(s) ? done : isDone(s) ? archived : open).push(s);
	return { open, archived, done };
}

/** When a chat marked done ends, from now: "in 11 h 40 min", "in 5 min", or "within a minute" once due. */
export function endsAtLabel(endsAt: string, now: number = Date.now()): string {
	const minutes = Math.ceil((Date.parse(endsAt) - now) / 60_000);
	if (!Number.isFinite(minutes) || minutes <= 1) return "within a minute";
	const h = Math.floor(minutes / 60);
	const m = minutes % 60;
	if (h === 0) return `in ${m} min`;
	return m === 0 ? `in ${h} h` : `in ${h} h ${m} min`;
}
