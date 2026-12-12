import { useEffect, useRef, useState } from "react";
import type { SessionView } from "../../shared/bridge";

const UNSEEN_KEY = "orc.sidebar.unseen-chats";

/**
 * The chats whose turn ended while another page was on screen. A chat joins
 * when it leaves `working` without being the open chat, and leaves once it is
 * opened or starts working again. Pure, so the rules are testable.
 */
export function nextUnseen(
	unseen: ReadonlySet<string>,
	previous: ReadonlyMap<string, string>,
	sessions: readonly Pick<SessionView, "id" | "status">[],
	selectedId: string | null,
): Set<string> {
	const live = new Set(sessions.map((s) => s.id));
	const next = new Set([...unseen].filter((id) => live.has(id)));
	for (const s of sessions) {
		if (s.id === selectedId || s.status === "working") next.delete(s.id);
		else if (previous.get(s.id) === "working") next.add(s.id);
	}
	if (selectedId) next.delete(selectedId);
	return next;
}

function sameSet(a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
	return a.size === b.size && [...a].every((id) => b.has(id));
}

/** {@link nextUnseen} over the live session list, kept across restarts. */
export function useUnseenChats(sessions: readonly SessionView[], selectedId: string | null): ReadonlySet<string> {
	const [unseen, setUnseen] = useState<Set<string>>(() => {
		try {
			const stored: unknown = JSON.parse(localStorage.getItem(UNSEEN_KEY) ?? "[]");
			return new Set(Array.isArray(stored) ? stored.filter((id): id is string => typeof id === "string") : []);
		} catch {
			return new Set();
		}
	});
	const previous = useRef<Map<string, string>>(new Map());
	useEffect(() => {
		// An empty list is a list still loading: keep what is stored until chats arrive.
		if (sessions.length === 0) return;
		// Captured now: React runs the updater later, after `previous` below has moved on.
		const before = previous.current;
		previous.current = new Map(sessions.map((s) => [s.id, s.status]));
		setUnseen((current) => {
			const next = nextUnseen(current, before, sessions, selectedId);
			if (sameSet(current, next)) return current;
			try {
				localStorage.setItem(UNSEEN_KEY, JSON.stringify([...next]));
			} catch {
				// Storage can be unavailable; the marks then last until the page reloads.
			}
			return next;
		});
	}, [sessions, selectedId]);
	return unseen;
}
