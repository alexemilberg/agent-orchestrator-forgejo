/**
 * The command palette (Ctrl+K) finds things and runs actions; it never sends
 * what is typed to an agent. Starting a chat opens the new-chat composer.
 *
 * Entries come in groups, ordered by GROUP_ORDER. With nothing typed only
 * entries marked `whenEmpty` show; typing filters every entry by its label
 * and keywords.
 */

export type PaletteGroup = "new" | "chat" | "chats" | "projects" | "actions";

/**
 * With nothing typed, starting a chat comes first. While searching, what was
 * searched for does: chats, then this chat's actions and projects, so typing
 * a chat's name and pressing Enter opens it.
 */
export const GROUP_ORDER: Record<"empty" | "searching", PaletteGroup[]> = {
	empty: ["new", "chat", "chats", "projects", "actions"],
	searching: ["chats", "chat", "projects", "new", "actions"],
};

export const GROUP_LABELS: Record<PaletteGroup, { empty: string; searching: string }> = {
	new: { empty: "New chat", searching: "New chat" },
	chat: { empty: "This chat", searching: "This chat" },
	chats: { empty: "Recent chats", searching: "Chats" },
	projects: { empty: "Projects", searching: "Projects" },
	actions: { empty: "Actions", searching: "Actions" },
};

export interface PaletteEntry {
	/** Stable across refreshes, so the highlighted row stays put. */
	id: string;
	group: PaletteGroup;
	label: string;
	/** Also searched, weaker than the label: a chat's project and branch. */
	keywords?: string[];
	whenEmpty?: boolean;
	/** Lower sorts first within the group, before the match score: open, done, ended chats. */
	tier?: number;
	/** Newer sorts first when all else is equal. */
	recency?: number;
}

/** Chats listed at most, so a search stays short. */
export const CHAT_LIMIT = 8;
const RECENT_LIMIT = 5;

/** Higher is better; null when some word of the query is missing. Each keyword is tested on its own. */
export function matchScore(label: string, keywords: string[], words: string[]): number | null {
	const l = label.toLowerCase();
	const others = keywords.map((k) => k.toLowerCase());
	let score = 0;
	for (const w of words) {
		if (l.startsWith(w)) score += 3;
		else if (l.includes(w)) score += 2;
		else if (others.some((k) => k.includes(w))) score += 1;
		else return null;
	}
	return score;
}

export function filterEntries<T extends PaletteEntry>(entries: T[], query: string): T[] {
	const words = query.toLowerCase().split(/\s+/).filter(Boolean);
	const scored = entries
		.map((entry, index) => ({
			entry,
			index,
			score: words.length === 0 ? (entry.whenEmpty ? 0 : null) : matchScore(entry.label, entry.keywords ?? [], words),
		}))
		.filter((s): s is typeof s & { score: number } => s.score !== null);

	const out: T[] = [];
	for (const group of GROUP_ORDER[words.length ? "searching" : "empty"]) {
		const inGroup = scored
			.filter((s) => s.entry.group === group)
			.sort(
				(a, b) =>
					(a.entry.tier ?? 0) - (b.entry.tier ?? 0) ||
					b.score - a.score ||
					(b.entry.recency ?? 0) - (a.entry.recency ?? 0) ||
					a.index - b.index,
			);
		const limit = group === "chats" ? (words.length ? CHAT_LIMIT : RECENT_LIMIT) : Infinity;
		out.push(...inGroup.slice(0, limit).map((s) => s.entry));
	}
	return out;
}

/** The row to highlight: the same entry as before if it is still listed, else the first. */
export function keepActive(entries: PaletteEntry[], activeId: string | null): string | null {
	if (activeId && entries.some((e) => e.id === activeId)) return activeId;
	return entries[0]?.id ?? null;
}
