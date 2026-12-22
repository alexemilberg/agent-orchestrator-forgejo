import { useSyncExternalStore } from "react";
import type { SessionView } from "../../shared/bridge";
import { daemonOf } from "../../shared/daemon-ids";
import { sidebarChats } from "./ended-chats";

/**
 * How the sidebar lists chats: `projects` is the tree, each project's chats
 * under it; `recent` is one flat list of every chat, the newest first.
 */
export type SidebarLayout = "projects" | "recent";

export const SIDEBAR_LAYOUT_KEY = "orc.sidebar.layout";

export function parseSidebarLayout(raw: string | null): SidebarLayout {
	return raw === "recent" ? "recent" : "projects";
}

const listeners = new Set<() => void>();

function readLayout(): SidebarLayout {
	try {
		return parseSidebarLayout(localStorage.getItem(SIDEBAR_LAYOUT_KEY));
	} catch {
		return "projects";
	}
}

export function setSidebarLayout(layout: SidebarLayout): void {
	try {
		localStorage.setItem(SIDEBAR_LAYOUT_KEY, layout);
	} catch {
		// Storage can be unavailable; the choice then lasts until the page reloads.
	}
	listeners.forEach((l) => l());
}

function subscribe(listener: () => void): () => void {
	listeners.add(listener);
	// Another window changed it.
	const onStorage = (e: StorageEvent) => {
		if (e.key === SIDEBAR_LAYOUT_KEY) listener();
	};
	window.addEventListener("storage", onStorage);
	return () => {
		listeners.delete(listener);
		window.removeEventListener("storage", onStorage);
	};
}

/** The sidebar's layout, kept across restarts and the same in every window. */
export function useSidebarLayout(): SidebarLayout {
	return useSyncExternalStore(subscribe, readLayout, () => "projects");
}

/**
 * The status a flat-sidebar card's left stripe shows, or null for a quiet
 * chat (idle, nothing unseen). Unlike the row fill (session-tint.ts) it also
 * marks chats that are settled but not plain idle: a failed last turn or an
 * exited agent stays red after it is seen, and a done or ended chat (shown
 * only while it is open) is grey.
 */
export type StripeStatus = "working" | "asking" | "ready" | "failed" | "settled";

export function stripeStatus(session: Pick<SessionView, "status" | "lastTurnError" | "isTerminated">, unseen: boolean): StripeStatus | null {
	if (session.status === "working") return "working";
	if (session.status === "needs_input") return "asking";
	if (session.isTerminated || session.status === "done") return "settled";
	if (session.status === "exited" || session.lastTurnError) return "failed";
	return unseen ? "ready" : null;
}

/**
 * The theme's hues a project marker can take (its terminal colours, so every
 * theme has its own). Magenta and cyan come first: no status uses them, so the
 * first projects never look like a status.
 */
export const PROJECT_HUES = ["magenta", "cyan", "blue", "green", "yellow", "red"] as const;
export type ProjectHue = (typeof PROJECT_HUES)[number];

/**
 * Each project's marker hue, handed out in the projects' order (the
 * daemons' lists, sorted by id), so projects differ until there are more than
 * hues. A project added before others in that order shifts their hues.
 */
export function projectHues(projectIds: string[]): Map<string, ProjectHue> {
	return new Map(projectIds.map((id, i) => [id, PROJECT_HUES[i % PROJECT_HUES.length]]));
}

/** When the chat last did something, for ordering chats from different daemons against each other. */
function activityTime(s: SessionView): number {
	for (const value of [s.activity.lastActivityAt, s.updatedAt, s.createdAt]) {
		const t = Date.parse(value);
		if (Number.isFinite(t)) return t;
	}
	return 0;
}

/**
 * Every project's chats in one list for the flat sidebar, the newest first,
 * with ended and done ones hidden as in the tree (see sidebarChats).
 *
 * `sessions` comes as useAllSessions gives it: each daemon's chats in that
 * daemon's order (the latest message first), one daemon after another. A
 * daemon's own order is kept; lists from several daemons are interleaved by
 * when each chat last did something.
 */
export function recentChats(sessions: SessionView[], selectedId: string | null): SessionView[] {
	const shown = sidebarChats(sessions, selectedId);
	const byDaemon = new Map<string, SessionView[]>();
	for (const s of shown) {
		// The chat's own id: a plain chat has no project.
		const daemon = daemonOf(s.id);
		const list = byDaemon.get(daemon);
		if (list) list.push(s);
		else byDaemon.set(daemon, [s]);
	}
	if (byDaemon.size <= 1) return shown;
	const lists = [...byDaemon.values()];
	const heads = lists.map(() => 0);
	const merged: SessionView[] = [];
	for (;;) {
		let pick = -1;
		for (let i = 0; i < lists.length; i++) {
			if (heads[i] >= lists[i].length) continue;
			if (pick < 0 || activityTime(lists[i][heads[i]]) > activityTime(lists[pick][heads[pick]])) pick = i;
		}
		if (pick < 0) return merged;
		merged.push(lists[pick][heads[pick]++]);
	}
}
