import { useSyncExternalStore } from "react";
import type { SessionView } from "../../shared/bridge";

/**
 * What the app is for right now: `code` is projects and their coding chats;
 * `chat` is plain chats, with no project and no coding tools (web search and
 * fetch only); `bots` is named bots with a lasting chat each (see
 * lib/bots.ts). They never mix: each mode lists only its own chats.
 */
export type AppMode = "code" | "chat" | "bots";

export const APP_MODE_KEY = "orc.app-mode";

export function parseAppMode(raw: string | null): AppMode {
	return raw === "chat" || raw === "bots" ? raw : "code";
}

/** A plain chat: no project, run in a folder of its own on its computer. */
export function isPlainChat(session: Pick<SessionView, "workspace">): boolean {
	return session.workspace?.kind === "chat";
}

/** The chats `mode` lists. Bots mode lists none: the daemon leaves bots out of its sessions and lists them on their own (`GET /bots`). */
export function chatsFor(mode: AppMode, sessions: SessionView[]): SessionView[] {
	if (mode === "bots") return [];
	return sessions.filter((s) => isPlainChat(s) === (mode === "chat"));
}

const listeners = new Set<() => void>();

function readMode(): AppMode {
	try {
		return parseAppMode(localStorage.getItem(APP_MODE_KEY));
	} catch {
		return "code";
	}
}

export function setAppMode(mode: AppMode): void {
	try {
		localStorage.setItem(APP_MODE_KEY, mode);
	} catch {
		// Storage can be unavailable; the choice then lasts until the page reloads.
	}
	listeners.forEach((l) => l());
}

function subscribe(listener: () => void): () => void {
	listeners.add(listener);
	// Another window changed it.
	const onStorage = (e: StorageEvent) => {
		if (e.key === APP_MODE_KEY) listener();
	};
	window.addEventListener("storage", onStorage);
	return () => {
		listeners.delete(listener);
		window.removeEventListener("storage", onStorage);
	};
}

/** The app's mode, kept across restarts and the same in every window. */
export function useAppMode(): AppMode {
	return useSyncExternalStore(subscribe, readMode, () => "code");
}
