import type { SessionView } from "../../shared/bridge";
import { useEffect, useState } from "react";
import { changeIdeas, laneOf, useIdeas, type Idea, type Lane } from "./ideas";

/**
 * What the board shows: every idea and every chat. A chat started from an
 * idea is one card (the chat, titled by the idea). A chat's own state decides
 * its lane, so marking it done or archiving it anywhere moves its card.
 */
export type BoardCard = { key: string; kind: "idea"; idea: Idea } | { key: string; kind: "chat"; session: SessionView; idea?: Idea };

/** How long an idea closed as done stays on the board: as long as a chat marked done waits before it ends. */
export const DONE_WINDOW_MS = 12 * 60 * 60 * 1000;

/** An idea closed as done (never started) whose window is over. One with no close time counts from when it was written. */
function doneExpired(idea: Idea, now: number): boolean {
	if (idea.closed !== "done" || idea.sessionId) return false;
	const closed = Date.parse(idea.closedAt ?? idea.createdAt);
	return Number.isNaN(closed) || now - closed >= DONE_WINDOW_MS;
}

/**
 * The stored ideas the board no longer needs, to delete: ideas closed as done
 * whose window is over, and ideas whose chat has ended. Deleting the second
 * kind (rather than hiding it while the chat is listed) keeps a finished idea
 * from coming back as "Chat not loaded" when its daemon is unreachable.
 */
export function staleIdeaIds(ideas: readonly Idea[], sessions: readonly SessionView[], now: number = Date.now()): string[] {
	const ended = new Set(sessions.filter((s) => s.isTerminated).map((s) => s.id));
	return ideas.filter((i) => doneExpired(i, now) || (i.sessionId !== undefined && ended.has(i.sessionId))).map((i) => i.id);
}

/** Open chats are Started; marked done or ended, Done; archived, Won't do. */
export function chatLane(s: Pick<SessionView, "isTerminated" | "endsAt" | "doneAt">): Lane {
	if (s.isTerminated || s.endsAt) return "done";
	if (s.doneAt) return "wont_do";
	return "started";
}

export function cardLane(card: BoardCard): Lane {
	return card.kind === "chat" ? chatLane(card.session) : laneOf(card.idea);
}

/** When the card last moved, for ordering the closed lanes newest first (ms; 0 unknown). */
function movedAt(card: BoardCard): number {
	const raw = card.kind === "chat" ? (card.session.endsAt ?? card.session.doneAt ?? card.session.updatedAt) : (card.idea.closedAt ?? card.idea.startedAt ?? card.idea.createdAt);
	const t = Date.parse(raw ?? "");
	return Number.isNaN(t) ? 0 : t;
}

/**
 * The cards in each lane. Ideas keep the board's order; Started follows the
 * chat list (latest message first); Done and Won't do put the latest move
 * first. An idea whose chat is not in the list (its daemon is down) stays a
 * card of its own, in the lane it was last seen in.
 *
 * Done is a window for taking things back, not a history: a chat leaves the
 * board once it has ended (the daemon cleaned it up), and an idea closed as
 * done leaves it `DONE_WINDOW_MS` after. The project page still lists ended
 * chats.
 */
export function boardLanes(ideas: readonly Idea[], sessions: readonly SessionView[], now: number = Date.now()): Record<Lane, BoardCard[]> {
	const byChat = new Map<string, Idea>();
	for (const idea of ideas) if (idea.sessionId) byChat.set(idea.sessionId, idea);
	const lanes: Record<Lane, BoardCard[]> = { ideas: [], started: [], done: [], wont_do: [] };
	const listed = new Set<string>();
	for (const session of sessions) {
		listed.add(session.id);
		if (session.isTerminated) continue;
		const card: BoardCard = { key: `chat:${session.id}`, kind: "chat", session, idea: byChat.get(session.id) };
		lanes[cardLane(card)].push(card);
	}
	for (const idea of ideas) {
		if (idea.sessionId && listed.has(idea.sessionId)) continue;
		if (doneExpired(idea, now)) continue;
		const card: BoardCard = { key: `idea:${idea.id}`, kind: "idea", idea };
		lanes[cardLane(card)].push(card);
	}
	for (const lane of ["done", "wont_do"] as const) lanes[lane].sort((a, b) => movedAt(b) - movedAt(a));
	return lanes;
}

/**
 * Whether a card may go to a lane: anywhere it is not already, with limits.
 * An ended chat stays in Done, and no chat goes back to Ideas. An idea whose
 * chat is not loaded cannot move. Ideas reorders its own cards.
 */
export function canDrop(card: BoardCard, lane: Lane): boolean {
	if (card.kind === "chat") return !card.session.isTerminated && lane !== "ideas" && chatLane(card.session) !== lane;
	if (card.idea.sessionId) return false;
	return lane === "ideas" || laneOf(card.idea) !== lane;
}

/** Deletes the ideas the board no longer needs (see staleIdeaIds): whenever the chat list changes, and once a minute. Mount once, in the main window. */
export function usePruneIdeas(sessions: readonly SessionView[]): void {
	const ideas = useIdeas();
	const [tick, setTick] = useState(0);
	useEffect(() => {
		const timer = setInterval(() => setTick((n) => n + 1), 60_000);
		return () => clearInterval(timer);
	}, []);
	useEffect(() => {
		const stale = new Set(staleIdeaIds(ideas, sessions));
		if (stale.size > 0) changeIdeas((list) => list.filter((i) => !stale.has(i.id)));
	}, [ideas, sessions, tick]);
}
