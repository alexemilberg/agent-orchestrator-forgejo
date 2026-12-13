import type { ProjectSummary, SessionView } from "../../shared/bridge";

/**
 * The command palette's rows: chats that match the query first, then one
 * "new chat" row per project, the current project's first. With a query the
 * new-chat rows start a chat with it as the first message; without one they
 * open the project's page.
 */
export type PaletteItem =
	| { kind: "chat"; session: SessionView; project?: ProjectSummary }
	| { kind: "new"; project: ProjectSummary };

const CHAT_LIMIT = 8;

function lastActive(s: SessionView): number {
	const t = Date.parse(s.activity?.lastActivityAt || s.createdAt);
	return Number.isNaN(t) ? 0 : t;
}

/** Higher is better; null when some word of the query is missing. */
export function matchScore(title: string, others: string[], words: string[]): number | null {
	const t = title.toLowerCase();
	const rest = others.join(" ").toLowerCase();
	let score = 0;
	for (const w of words) {
		if (t.startsWith(w)) score += 3;
		else if (t.includes(w)) score += 2;
		else if (rest.includes(w)) score += 1;
		else return null;
	}
	return score;
}

export function paletteItems(
	query: string,
	projects: ProjectSummary[],
	sessions: SessionView[],
	currentProjectId: string | null,
	titleOf: (s: SessionView) => string,
): PaletteItem[] {
	const words = query.toLowerCase().split(/\s+/).filter(Boolean);
	const byId = new Map(projects.map((p) => [p.id, p]));

	const chats = sessions
		.map((session) => {
			const project = byId.get(session.projectId);
			const score = words.length === 0 ? (session.isTerminated ? null : 0) : matchScore(titleOf(session), [project?.name ?? "", session.branch ?? ""], words);
			return { session, project, score };
		})
		.filter((c): c is typeof c & { score: number } => c.score !== null)
		.sort((a, b) => Number(a.session.isTerminated) - Number(b.session.isTerminated) || b.score - a.score || lastActive(b.session) - lastActive(a.session))
		.slice(0, CHAT_LIMIT)
		.map(({ session, project }): PaletteItem => ({ kind: "chat", session, project }));

	const startable = projects.filter((p) => !p.folderMissing);
	const current = startable.find((p) => p.id === currentProjectId);
	const ordered = current ? [current, ...startable.filter((p) => p !== current)] : startable;
	const news = ordered.map((project): PaletteItem => ({ kind: "new", project }));

	return [...chats, ...news];
}
