import { useCallback, useEffect, useRef, useState } from "react";
import type { AgentAccount, ChangeEvent, ConversationSkillsResponse, ConversationSnapshot, DaemonState, ModelsResponse, ProjectSummary, SessionView, UpdateState } from "../shared/bridge";
import { api } from "./lib/api";
import { getBridge } from "./bridge";

/**
 * The models and permission modes to offer: a chat's (`sessionId`), or what
 * a new chat with `agent` can start with. Loaded again whenever `key` changes, so a
 * chat's list follows its agent starting and its settings changing.
 */
export function useModels(sessionId: string | null, key: string, enabled: boolean, agent = "claude-code"): ModelsResponse | null {
	const [models, setModels] = useState<ModelsResponse | null>(null);
	useEffect(() => {
		if (!enabled) return;
		let current = true;
		void (sessionId ? api.getSessionModels(sessionId) : api.getAgentModels(agent)).then((res) => {
			if (current && res.ok) setModels(res.data);
		});
		return () => {
			current = false;
		};
	}, [sessionId, key, enabled, agent]);
	return models;
}

const NO_SKILLS: ConversationSkillsResponse = { skills: [], fromOtherProject: false };

/** Where a composer's slash commands come from: its chat, or a new chat's agent and project. */
export type SlashCommandSource = { sessionId: string } | { agent: string; projectId: string };

/** One read of a composer's slash commands; null when the daemon could not answer. */
export async function fetchSlashCommands(source: SlashCommandSource): Promise<ConversationSkillsResponse | null> {
	const res = "sessionId" in source ? await api.getSessionSkills(source.sessionId) : await api.getAgentSkills(source.agent, source.projectId);
	return res.ok ? { skills: res.data.skills ?? [], fromOtherProject: res.data.fromOtherProject === true } : null;
}

/**
 * The slash commands to offer in a composer's `/` menu. Loaded whenever
 * `key` changes from 0 (the composer bumps it each time the menu opens, so
 * skills added meanwhile show up), not before: a composer never given a `/`
 * asks for nothing. The last list stays while a new one loads, and on failure.
 */
export function useSlashCommands(source: SlashCommandSource, key: number, enabled: boolean): ConversationSkillsResponse {
	const [commands, setCommands] = useState<ConversationSkillsResponse>(NO_SKILLS);
	const sessionId = "sessionId" in source ? source.sessionId : null;
	const agent = "agent" in source ? source.agent : null;
	const projectId = "projectId" in source ? source.projectId : null;
	// Another chat or agent: its own list, not the last one's.
	useEffect(() => setCommands(NO_SKILLS), [sessionId, agent, projectId]);
	useEffect(() => {
		if (!enabled || key === 0) return;
		let current = true;
		void fetchSlashCommands(source).then((list) => {
			if (current && list) setCommands(list);
		});
		return () => {
			current = false;
		};
	}, [sessionId, agent, projectId, key, enabled]);
	return commands;
}

/** How often the sidebar asks for Claude's limits; the daemon keeps a reading as long. */
const USAGE_POLL_MS = 60_000;

export interface ClaudeUsageState {
	/** The computer's own Claude Code login (`device-claude`), once read. */
	account: AgentAccount | null;
	/** Why the last request failed, when it did and nothing was read before. */
	error: string | null;
	refreshing: boolean;
	/** Asks Claude Code again now. */
	refresh: () => void;
}

/**
 * Claude's usage limits, read while the daemon is up: on start, every minute
 * while the window is visible, and when it comes back into view.
 */
export function useClaudeUsage(enabled: boolean): ClaudeUsageState {
	const [account, setAccount] = useState<AgentAccount | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [refreshing, setRefreshing] = useState(false);
	const load = useRef<(refresh: boolean) => Promise<void>>(async () => {});
	useEffect(() => {
		if (!enabled) return;
		let live = true;
		load.current = async (refresh) => {
			const res = await api.listAgentAccounts(refresh);
			if (!live) return;
			if (res.ok) {
				setAccount(res.data.accounts.find((a) => a.provider === "claude" && a.device) ?? null);
				setError(null);
			} else {
				setError(res.error.message);
			}
		};
		void load.current(false);
		const tick = () => {
			if (document.visibilityState === "visible") void load.current(false);
		};
		const timer = window.setInterval(tick, USAGE_POLL_MS);
		document.addEventListener("visibilitychange", tick);
		return () => {
			live = false;
			window.clearInterval(timer);
			document.removeEventListener("visibilitychange", tick);
		};
	}, [enabled]);
	const refresh = useCallback(() => {
		setRefreshing(true);
		void load.current(true).finally(() => setRefreshing(false));
	}, []);
	return { account, error, refreshing, refresh };
}

export function useDaemonState(): DaemonState {
	const [state, setState] = useState<DaemonState>({ phase: "starting" });
	useEffect(() => {
		const bridge = getBridge();
		let live = true;
		const unsubscribe = bridge.onDaemonState((next) => {
			if (live) setState(next);
		});
		void bridge.getDaemonState().then((initial) => {
			if (live) setState(initial);
		});
		return () => {
			live = false;
			unsubscribe();
		};
	}, []);
	return state;
}

/** The app updater's state; `unsupported` until it is known. */
export function useUpdateState(): UpdateState {
	const [state, setState] = useState<UpdateState>({ current: "", phase: "unsupported" });
	useEffect(() => {
		const bridge = getBridge();
		let live = true;
		const unsubscribe = bridge.onUpdateState((next) => {
			if (live) setState(next);
		});
		void bridge.getUpdateState().then((initial) => {
			if (live) setState(initial);
		});
		return () => {
			live = false;
			unsubscribe();
		};
	}, []);
	return state;
}

/** Calls `listener` for every live change from the daemon. */
export function useDaemonEvents(listener: (event: ChangeEvent) => void): void {
	const ref = useRef(listener);
	ref.current = listener;
	useEffect(() => getBridge().onDaemonEvent((event) => ref.current(event)), []);
}

export interface ProjectsState {
	projects: ProjectSummary[];
	/** True until the first list for the current daemon has loaded. */
	loading: boolean;
	error: string | null;
	/** Bumped each time a list loads, so callers can tell a fresh list from an old one. */
	version: number;
	refresh: () => Promise<void>;
}

/** The project list, reloaded when the daemon (re)starts and on project changes. */
export function useProjects(daemon: DaemonState): ProjectsState {
	const [projects, setProjects] = useState<ProjectSummary[]>([]);
	const [loading, setLoading] = useState(true);
	const [error, setError] = useState<string | null>(null);
	const [version, setVersion] = useState(0);
	const ready = daemon.phase === "ready";
	const daemonKey = daemon.phase === "ready" ? `${daemon.pid}:${daemon.port}` : null;
	// Only the newest request may update state; an older one can finish later.
	const latest = useRef(0);

	const refresh = useCallback(async () => {
		if (!ready) return;
		const request = ++latest.current;
		const res = await api.listProjects();
		if (request !== latest.current) return;
		if (res.ok) {
			setProjects(res.data.projects);
			setVersion((v) => v + 1);
			setError(null);
		} else {
			setError(res.error.message);
		}
		setLoading(false);
	}, [ready]);

	useEffect(() => {
		if (!daemonKey) {
			setLoading(true);
			return;
		}
		void refresh();
	}, [daemonKey, refresh]);

	useDaemonEvents((event) => {
		if (event.type.startsWith("project_")) void refresh();
	});

	return { projects, loading, error, version, refresh };
}

/**
 * Wraps a loader so bursts of change events become few requests: at most one
 * load in flight, at most one queued behind it, and at least `minGapMs`
 * between starts. A streaming reply sends ~10 events a second; the view
 * refreshes at most that often, never piling up requests.
 */
export function useCoalescedLoader(load: () => Promise<void>, minGapMs: number): () => void {
	const loadRef = useRef(load);
	loadRef.current = load;
	const state = useRef({ running: false, queued: false, lastStart: 0, timer: undefined as ReturnType<typeof setTimeout> | undefined });

	// Forget a cancelled timer too: StrictMode (and any re-mount) runs this
	// cleanup and then the effects again, which must be able to schedule.
	useEffect(
		() => () => {
			const s = state.current;
			clearTimeout(s.timer);
			s.timer = undefined;
		},
		[],
	);

	return useCallback(() => {
		const s = state.current;
		const run = async () => {
			s.timer = undefined;
			s.running = true;
			s.queued = false;
			s.lastStart = Date.now();
			try {
				await loadRef.current();
			} finally {
				s.running = false;
				if (s.queued) schedule();
			}
		};
		const schedule = () => {
			if (s.running) {
				s.queued = true;
				return;
			}
			if (s.timer !== undefined) return;
			const wait = Math.max(0, s.lastStart + minGapMs - Date.now());
			s.timer = setTimeout(() => void run(), wait);
		};
		schedule();
	}, [minGapMs]);
}

/** One project's chats, the one with the latest message first, kept current by session events. */
export function useSessions(projectId: string | null, daemon: DaemonState): { sessions: SessionView[]; loaded: boolean; refresh: () => void } {
	const [sessions, setSessions] = useState<SessionView[]>([]);
	const [loaded, setLoaded] = useState(false);
	const daemonKey = daemon.phase === "ready" ? `${daemon.pid}:${daemon.port}` : null;
	const current = useRef(projectId);
	current.current = projectId;

	const refresh = useCoalescedLoader(async () => {
		const project = current.current;
		if (!project) return;
		const res = await api.listSessions(project);
		if (current.current !== project) return;
		if (res.ok) setSessions(res.data.sessions);
		setLoaded(true);
	}, 250);

	useEffect(() => {
		setSessions([]);
		setLoaded(false);
		if (projectId && daemonKey) refresh();
	}, [projectId, daemonKey, refresh]);

	useDaemonEvents((event) => {
		if (projectId && event.projectId === projectId && event.type.startsWith("session_")) refresh();
	});

	return { sessions, loaded, refresh };
}

/** Every project's chats, the one with the latest message first, kept current by session events (for the sidebar). */
export function useAllSessions(daemon: DaemonState): SessionView[] {
	const [sessions, setSessions] = useState<SessionView[]>([]);
	const daemonKey = daemon.phase === "ready" ? `${daemon.pid}:${daemon.port}` : null;

	const currentDaemon = useRef(daemonKey);
	currentDaemon.current = daemonKey;

	const refresh = useCoalescedLoader(async () => {
		const asked = currentDaemon.current;
		if (!asked) return;
		const res = await api.listAllSessions();
		// An answer from a daemon that has since stopped or restarted is stale.
		if (res.ok && currentDaemon.current === asked) setSessions(res.data.sessions);
	}, 250);

	// Like useSessions: a stopped or restarted daemon's list is dropped, not shown as current.
	useEffect(() => {
		setSessions([]);
		if (daemonKey) refresh();
	}, [daemonKey, refresh]);

	useDaemonEvents((event) => {
		if (event.type.startsWith("session_") || event.type.startsWith("project_")) refresh();
	});

	return sessions;
}

/** A chat's conversation, refreshed on its session's events. */
export function useConversation(sessionId: string, daemon: DaemonState): { conversation: ConversationSnapshot | null; error: string | null; refresh: () => void } {
	const [conversation, setConversation] = useState<ConversationSnapshot | null>(null);
	const [error, setError] = useState<string | null>(null);
	const daemonKey = daemon.phase === "ready" ? `${daemon.pid}:${daemon.port}` : null;

	const refresh = useCoalescedLoader(async () => {
		const res = await api.getConversation(sessionId);
		if (res.ok) {
			setConversation(res.data);
			setError(null);
		} else {
			setError(res.error.message);
		}
	}, 100);

	useEffect(() => {
		if (daemonKey) refresh();
	}, [sessionId, daemonKey, refresh]);

	useDaemonEvents((event) => {
		if (event.sessionId === sessionId) refresh();
	});

	return { conversation, error, refresh };
}

/**
 * Whether the app uses a daemon on another machine. Folders it names are on
 * the server, so "Open in" and "Open folder" are hidden then.
 */
export function useIsRemote(): boolean {
	return useDaemonState().remote !== undefined;
}
