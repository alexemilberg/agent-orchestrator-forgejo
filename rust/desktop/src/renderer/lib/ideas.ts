import { useSyncExternalStore } from "react";

/**
 * The idea board: notes to start a chat from later. App-wide, not tied to a
 * daemon, so it lives in this app's storage (Electron's `userData`, under
 * `~/.orc`). An idea sits in the Ideas lane until a chat is started from it;
 * it then moves to the Started lane and remembers that chat.
 */
export interface Idea {
	id: string;
	/** The note, and the chat's first message once it starts. */
	text: string;
	/** The project to start it in (qualified id), when chosen; otherwise asked for at start. */
	projectId: string | null;
	createdAt: string;
	/** The chat started from it (qualified id): set once it moves to Started. */
	sessionId?: string;
	startedAt?: string;
	/** Taken off the board as done or as not going to be done; it sits in that lane until reopened. */
	closed?: Closed;
	closedAt?: string;
}

export type Closed = "done" | "wont_do";
export type Lane = "ideas" | "started" | Closed;

export const LANES: readonly { id: Lane; name: string }[] = [
	{ id: "ideas", name: "Ideas" },
	{ id: "started", name: "Started" },
	{ id: "done", name: "Done" },
	{ id: "wont_do", name: "Won't do" },
];

export function laneOf(idea: Pick<Idea, "sessionId" | "closed">): Lane {
	return idea.closed ?? (idea.sessionId ? "started" : "ideas");
}

/** The idea's first non-empty line: its card title. */
export function ideaTitle(text: string): string {
	return (
		text
			.split("\n")
			.map((l) => l.trim())
			.find(Boolean) ?? ""
	);
}

/** Everything after the title line, trimmed: the card's muted body. */
export function ideaBody(text: string): string {
	const lines = text.trim().split("\n");
	return lines.slice(1).join("\n").trim();
}

/** An idea's text from its title and description: the title line, a blank line, then the description. */
export function joinIdea(title: string, body: string): string {
	const t = title.trim().replace(/\s*\n\s*/g, " ");
	const b = body.trim();
	return b ? `${t}\n\n${b}` : t;
}

/** New ideas go on top of the Ideas lane. */
export function addIdea(list: readonly Idea[], idea: Idea): Idea[] {
	return [idea, ...list];
}

export function updateIdea(list: readonly Idea[], id: string, change: Partial<Pick<Idea, "text" | "projectId">>): Idea[] {
	return list.map((i) => (i.id === id ? { ...i, ...change } : i));
}

export function removeIdea(list: readonly Idea[], id: string): Idea[] {
	return list.filter((i) => i.id !== id);
}

/** Moves the idea in front of `beforeId`, or to the end when that is null (or itself). */
export function moveIdea(list: readonly Idea[], id: string, beforeId: string | null): Idea[] {
	const idea = list.find((i) => i.id === id);
	if (!idea || beforeId === id) return [...list];
	const rest = list.filter((i) => i.id !== id);
	const at = beforeId === null ? -1 : rest.findIndex((i) => i.id === beforeId);
	if (at < 0) return [...rest, idea];
	return [...rest.slice(0, at), idea, ...rest.slice(at)];
}

/** The idea's chat has started, in `projectId`: it moves to Started, newest first. */
export function markStarted(list: readonly Idea[], id: string, projectId: string, sessionId: string, now: string): Idea[] {
	const idea = list.find((i) => i.id === id);
	if (!idea) return [...list];
	return [{ ...opened(idea), projectId, sessionId, startedAt: now }, ...list.filter((i) => i.id !== id)];
}

function opened(idea: Idea): Idea {
	const next = { ...idea };
	delete next.closed;
	delete next.closedAt;
	return next;
}

/** Takes the idea off the board as done or won't do: it moves to that lane, newest first. */
export function closeIdea(list: readonly Idea[], id: string, as: Closed, now: string): Idea[] {
	const idea = list.find((i) => i.id === id);
	if (!idea) return [...list];
	return [{ ...idea, closed: as, closedAt: now }, ...list.filter((i) => i.id !== id)];
}

/** Puts a closed idea back: to Started when it has a chat, otherwise to Ideas. It keeps its place in the list. */
export function reopenIdea(list: readonly Idea[], id: string): Idea[] {
	return list.map((i) => (i.id === id ? opened(i) : i));
}

/** Reads a stored list, keeping only well-formed ideas. */
export function parseIdeas(raw: string | null): Idea[] {
	if (!raw) return [];
	let stored: unknown;
	try {
		stored = JSON.parse(raw);
	} catch {
		return [];
	}
	if (!Array.isArray(stored)) return [];
	const out: Idea[] = [];
	for (const v of stored) {
		if (!v || typeof v !== "object") continue;
		const o = v as Record<string, unknown>;
		if (typeof o.id !== "string" || typeof o.text !== "string" || typeof o.createdAt !== "string") continue;
		const idea: Idea = { id: o.id, text: o.text, projectId: typeof o.projectId === "string" ? o.projectId : null, createdAt: o.createdAt };
		if (typeof o.sessionId === "string") {
			idea.sessionId = o.sessionId;
			if (typeof o.startedAt === "string") idea.startedAt = o.startedAt;
		}
		if (o.closed === "done" || o.closed === "wont_do") {
			idea.closed = o.closed;
			if (typeof o.closedAt === "string") idea.closedAt = o.closedAt;
		}
		out.push(idea);
	}
	return out;
}

// The store: one list for the app, kept in localStorage and shared between
// windows through the `storage` event.

const KEY = "orc.board.ideas";
let ideas: Idea[] | null = null;
const listeners = new Set<() => void>();

function read(): Idea[] {
	if (ideas === null) {
		try {
			ideas = parseIdeas(localStorage.getItem(KEY));
		} catch {
			ideas = [];
		}
	}
	return ideas;
}

function subscribe(listener: () => void): () => void {
	listeners.add(listener);
	if (listeners.size === 1 && typeof window !== "undefined") window.addEventListener("storage", onStorage);
	return () => {
		listeners.delete(listener);
		if (listeners.size === 0 && typeof window !== "undefined") window.removeEventListener("storage", onStorage);
	};
}

function onStorage(e: StorageEvent) {
	if (e.key !== KEY) return;
	ideas = parseIdeas(e.newValue);
	listeners.forEach((l) => l());
}

/** Applies `change` to the stored list. */
export function changeIdeas(change: (list: readonly Idea[]) => Idea[]): void {
	ideas = change(read());
	try {
		localStorage.setItem(KEY, JSON.stringify(ideas));
	} catch {
		// Storage can be unavailable; the board then lasts until the app reloads.
	}
	listeners.forEach((l) => l());
}

export function useIdeas(): readonly Idea[] {
	return useSyncExternalStore(subscribe, read);
}

export function newIdea(text: string, projectId: string | null): Idea {
	return { id: crypto.randomUUID(), text: text.trim(), projectId, createdAt: new Date().toISOString() };
}
