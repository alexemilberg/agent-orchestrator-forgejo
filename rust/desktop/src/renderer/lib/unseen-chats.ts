import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { SessionView } from "../../shared/bridge";
import { daemonOf, LOCAL_DAEMON, qualify } from "../../shared/daemon-ids";
import { getBridge } from "../bridge";

const UNSEEN_KEY = "orc.sidebar.unseen-chats";

/**
 * The chats whose turn ended while none of the app's windows showed them. A
 * chat joins when it leaves `working` without being on screen, and leaves
 * once it is on screen (open in the main window or in a window of its own)
 * or starts working again. Pure, so the rules are testable.
 */
export function nextUnseen(
	unseen: ReadonlySet<string>,
	previous: ReadonlyMap<string, string>,
	sessions: readonly Pick<SessionView, "id" | "status">[],
	onScreen: ReadonlySet<string>,
): Set<string> {
	const live = new Set(sessions.map((s) => s.id));
	// A daemon with no chats in the list is down or still loading: its marks stay.
	const listed = new Set(sessions.map((s) => daemonOf(s.id)));
	const next = new Set([...unseen].filter((id) => live.has(id) || !listed.has(daemonOf(id))));
	for (const s of sessions) {
		if (onScreen.has(s.id) || s.status === "working") next.delete(s.id);
		else if (previous.get(s.id) === "working") next.add(s.id);
	}
	for (const id of onScreen) next.delete(id);
	return next;
}

function sameSet(a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
	return a.size === b.size && [...a].every((id) => b.has(id));
}

function watchVisibility(listener: () => void): () => void {
	document.addEventListener("visibilitychange", listener);
	return () => document.removeEventListener("visibilitychange", listener);
}

/** Whether this window can be seen: not hidden to the tray, nor minimised. */
export function usePageVisible(): boolean {
	return useSyncExternalStore(watchVisibility, () => document.visibilityState === "visible");
}

/** The chats open in windows of their own, as the main process reports them. */
export function useChatWindows(): readonly string[] {
	const [ids, setIds] = useState<readonly string[]>([]);
	useEffect(() => {
		const bridge = getBridge();
		let live = true;
		// A change can arrive before the first answer; the later one wins.
		let changed = false;
		const unsubscribe = bridge.onChatWindows((next) => {
			changed = true;
			setIds(next);
		});
		void bridge.getChatWindows().then(
			(next) => {
				if (live && !changed) setIds(next);
			},
			() => {},
		);
		return () => {
			live = false;
			unsubscribe();
		};
	}, []);
	return ids;
}

/**
 * {@link nextUnseen} over the live session list, kept across restarts. A chat
 * counts as on screen when it is `selectedId` here or has a window of its own.
 * Ids are qualified (`<daemonId>:<id>`); ones stored before several daemons
 * have no daemon in front and were this computer's.
 */
export function useUnseenChats(sessions: readonly SessionView[], selectedId: string | null): ReadonlySet<string> {
	const chatWindows = useChatWindows();
	const onScreenKey = [selectedId ?? "", ...chatWindows].join("\n");
	const onScreen = useMemo(() => new Set(onScreenKey.split("\n").filter(Boolean)), [onScreenKey]);
	const [unseen, setUnseen] = useState<Set<string>>(() => {
		try {
			const stored: unknown = JSON.parse(localStorage.getItem(UNSEEN_KEY) ?? "[]");
			const ids = Array.isArray(stored) ? stored.filter((id): id is string => typeof id === "string") : [];
			return new Set(ids.map((id) => (id.includes(":") ? id : qualify(LOCAL_DAEMON, id))));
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
			const next = nextUnseen(current, before, sessions, onScreen);
			if (sameSet(current, next)) return current;
			try {
				localStorage.setItem(UNSEEN_KEY, JSON.stringify([...next]));
			} catch {
				// Storage can be unavailable; the marks then last until the page reloads.
			}
			return next;
		});
	}, [sessions, onScreen]);
	return unseen;
}
