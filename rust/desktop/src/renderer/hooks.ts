import { createContext, createElement, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { AgentAccount, ChangeEvent, ConversationSkillsResponse, ConversationSnapshot, DaemonInfo, DaemonState, ModelsResponse, ProjectSummary, SessionView, UpdateState } from "../shared/bridge";
import { daemonOf, LOCAL_DAEMON, qualify } from "../shared/daemon-ids";
import { api } from "./lib/api";
import { isBotSession, type Bot, type BotGrant, type BotMemory, type BotPlugin, type BotTask } from "./lib/bots";
import type { Schedule, ScheduleRun } from "./lib/schedules";
import { getBridge } from "./bridge";

/** What a list of models is for: a chat, or a new chat with `agent` on a daemon. */
export type ModelsSource = { sessionId: string } | { daemonId: string; agent: string };

/**
 * The models and permission modes to offer: a chat's, or what a new chat
 * with an agent can start with. Loaded again whenever `key` changes, so a
 * chat's list follows its agent starting and its settings changing.
 */
export function useModels(source: ModelsSource, key: string, enabled: boolean): ModelsResponse | null {
	// A chat's pickers keep the last catalog while the next chat's loads, rather than flash the fallback.
	return useModelsState(source, key, enabled).last;
}

export interface ModelsState {
	/** The source's catalog; null until it loads (never another source's). */
	catalog: ModelsResponse | null;
	/** Whether a read for this source has answered, loaded or failed; true while disabled, as no read will come. */
	settled: boolean;
	/** The last catalog loaded, for this source or the one before it. */
	last: ModelsResponse | null;
}

interface LoadedModels {
	source: string;
	/** Null when the read for `source` failed. */
	catalog: ModelsResponse | null;
	last: ModelsResponse | null;
}

/**
 * `useModels`, also saying whether the read has answered. `catalog` is never
 * a catalog read for another source (the agent or daemon before a switch): it
 * may offer modes this one does not. Reloads for the same source keep showing
 * the last catalog until the new one arrives.
 */
export function useModelsState(source: ModelsSource, key: string, enabled: boolean): ModelsState {
	const sessionId = "sessionId" in source ? source.sessionId : null;
	const daemonId = "daemonId" in source ? source.daemonId : null;
	const agent = "agent" in source ? source.agent : null;
	const sourceKey = sessionId ? `session:${sessionId}` : `agent:${daemonId ?? LOCAL_DAEMON}:${agent ?? "claude-code"}`;
	const [loaded, setLoaded] = useState<LoadedModels | null>(null);
	useEffect(() => {
		if (!enabled) return;
		let current = true;
		void (sessionId ? api.getSessionModels(sessionId) : api.getAgentModels(daemonId ?? LOCAL_DAEMON, agent ?? "claude-code")).then((res) => {
			if (!current) return;
			setLoaded((prev) => ({
				source: sourceKey,
				// A failed reload keeps the catalog already shown for this source.
				catalog: res.ok ? res.data : prev?.source === sourceKey ? prev.catalog : null,
				last: res.ok ? res.data : (prev?.last ?? null),
			}));
		});
		return () => {
			current = false;
		};
	}, [sessionId, daemonId, agent, sourceKey, key, enabled]);
	const mine = loaded?.source === sourceKey ? loaded : null;
	return { catalog: mine?.catalog ?? null, settled: !enabled || mine !== null, last: loaded?.last ?? null };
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
 * Claude's usage limits on `daemonId`'s machine, read while that daemon is
 * up (null: none is): on start, every minute while the window is visible, and
 * when it comes back into view.
 */
export function useClaudeUsage(daemonId: string | null): ClaudeUsageState {
	const [account, setAccount] = useState<AgentAccount | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [refreshing, setRefreshing] = useState(false);
	const load = useRef<(refresh: boolean) => Promise<void>>(async () => {});
	useEffect(() => {
		setAccount(null);
		setError(null);
		if (!daemonId) return;
		let live = true;
		load.current = async (refresh) => {
			const res = await api.listAgentAccounts(daemonId, refresh);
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
	}, [daemonId]);
	const refresh = useCallback(() => {
		setRefreshing(true);
		void load.current(true).finally(() => setRefreshing(false));
	}, []);
	return { account, error, refreshing, refresh };
}

/** The daemons the app is connected to; null until the main process has said. */
export type Daemons = DaemonInfo[] | null;

const DaemonsContext = createContext<Daemons>(null);

/** Follows the daemon list from the main process. Mount once per window, around everything that reads it. */
export function DaemonsProvider({ children }: { children: ReactNode }) {
	const [daemons, setDaemons] = useState<Daemons>(null);
	useEffect(() => {
		const bridge = getBridge();
		let live = true;
		// A change can arrive before the first answer; the later one wins.
		let changed = false;
		const unsubscribe = bridge.onDaemons((next) => {
			changed = true;
			if (live) setDaemons(next);
		});
		void bridge.getDaemons().then((initial) => {
			if (live && !changed) setDaemons(initial);
		});
		return () => {
			live = false;
			unsubscribe();
		};
	}, []);
	return createElement(DaemonsContext.Provider, { value: daemons }, children);
}

/** Every daemon the app is connected to (this computer's first); null until known. */
export function useDaemons(): Daemons {
	return useContext(DaemonsContext);
}

const STARTING: DaemonState = { phase: "starting" };

/** The state of the daemon a qualified project or chat id belongs to, or of `daemonId` itself. */
export function useDaemonState(daemonId: string): DaemonState {
	const daemons = useDaemons();
	return daemons?.find((d) => d.id === daemonId)?.state ?? STARTING;
}

/** Changes when the daemon (re)starts or reconnects; null while it is not ready. */
export function readyKey(state: DaemonState | undefined): string | null {
	return state?.phase === "ready" ? `${state.pid}:${state.port}:${state.version}` : null;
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

/**
 * Calls `listener` for every live change from any daemon, with its project
 * and chat ids qualified (`<daemonId>:<id>`) like everything else here.
 */
export function useDaemonEvents(listener: (event: ChangeEvent) => void): void {
	const ref = useRef(listener);
	ref.current = listener;
	useEffect(
		() =>
			getBridge().onDaemonEvent((event) =>
				ref.current({
					...event,
					projectId: event.projectId ? qualify(event.daemonId, event.projectId) : event.projectId,
					sessionId: event.sessionId ? qualify(event.daemonId, event.sessionId) : event.sessionId,
				}),
			),
		[],
	);
}

/** One daemon's project list. */
export interface DaemonProjects {
	projects: ProjectSummary[];
	/** True until the first list since the daemon became ready has loaded. */
	loading: boolean;
	error: string | null;
	/** The value of `ProjectsState.version` when this list last loaded. */
	loadedAt: number;
}

export interface ProjectsState {
	/** Every daemon's projects, in the daemons' order; ids are qualified. Daemons that are not ready have none here. */
	projects: ProjectSummary[];
	/** True until every ready daemon's first list has loaded. */
	loading: boolean;
	/** Loaded, and no daemon is still starting. */
	settled: boolean;
	/** Each ready daemon's list. */
	byDaemon: ReadonlyMap<string, DaemonProjects>;
	/** Bumped each time any list loads, so callers can tell a fresh list from an old one. */
	version: number;
	/** Loads `daemonId`'s list again. */
	refresh: (daemonId: string) => Promise<void>;
}

/** Every daemon's project list, reloaded when a daemon (re)starts and on its project changes. */
export function useProjects(daemons: Daemons): ProjectsState {
	const [lists, setLists] = useState<ReadonlyMap<string, DaemonProjects>>(new Map());
	const [version, setVersion] = useState(0);
	const versionRef = useRef(0);
	// Per daemon: only the newest request may update state; an older one can finish later.
	const latest = useRef(new Map<string, number>());
	const keys = useRef(new Map<string, string | null>());
	keys.current = new Map((daemons ?? []).map((d) => [d.id, readyKey(d.state)]));

	const refresh = useCallback(async (daemonId: string) => {
		const key = keys.current.get(daemonId);
		if (!key) return;
		const request = (latest.current.get(daemonId) ?? 0) + 1;
		latest.current.set(daemonId, request);
		const res = await api.listProjects(daemonId);
		// Superseded, or the daemon stopped, restarted or went away meanwhile.
		if (latest.current.get(daemonId) !== request || keys.current.get(daemonId) !== key) return;
		const loadedAt = ++versionRef.current;
		setVersion(loadedAt);
		setLists((current) => {
			const before = current.get(daemonId);
			const next = new Map(current);
			next.set(
				daemonId,
				res.ok
					? { projects: res.data.projects, loading: false, error: null, loadedAt }
					: { projects: before?.projects ?? [], loading: false, error: res.error.message, loadedAt: before?.loadedAt ?? 0 },
			);
			return next;
		});
	}, []);

	// A daemon that (re)started loads its list; one that stopped or went away drops it.
	const readyKeys = (daemons ?? []).map((d) => `${d.id}=${readyKey(d.state) ?? ""}`).join("|");
	const seen = useRef(new Map<string, string>());
	useEffect(() => {
		const now = new Map((daemons ?? []).flatMap((d) => {
			const key = readyKey(d.state);
			return key ? [[d.id, key] as const] : [];
		}));
		const started = [...now].filter(([id, key]) => seen.current.get(id) !== key).map(([id]) => id);
		seen.current = now;
		setLists((current) => {
			let changed = false;
			const next = new Map(current);
			for (const id of current.keys()) {
				if (!now.has(id)) {
					next.delete(id);
					changed = true;
				}
			}
			for (const id of started) {
				next.set(id, { projects: [], loading: true, error: null, loadedAt: 0 });
				changed = true;
			}
			return changed ? next : current;
		});
		for (const id of started) void refresh(id);
	}, [readyKeys, refresh]);

	useDaemonEvents((event) => {
		if (event.type.startsWith("project_")) void refresh(event.daemonId);
	});

	const order = (daemons ?? []).map((d) => d.id).join("|");
	const projects = useMemo(() => (order ? order.split("|") : []).flatMap((id) => lists.get(id)?.projects ?? []), [order, lists]);
	const loading = daemons === null || (daemons.some((d) => d.state.phase === "ready") && (daemons ?? []).some((d) => d.state.phase === "ready" && (lists.get(d.id)?.loading ?? true)));

	// Unlike `loading`, also waits for daemons still starting: then `projects` is all there is.
	const settled = !loading && (daemons ?? []).every((d) => d.state.phase !== "starting");

	return { projects, loading, settled, byDaemon: lists, version, refresh };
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

/** One project's chats (`projectId` qualified), the one with the latest message first, kept current by session events. */
export function useSessions(projectId: string | null, daemon: DaemonState): { sessions: SessionView[]; loaded: boolean; refresh: () => void } {
	const [sessions, setSessions] = useState<SessionView[]>([]);
	const [loaded, setLoaded] = useState(false);
	const daemonKey = readyKey(daemon);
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

/**
 * Every daemon's chats, kept current by session events (for the sidebar).
 * Each daemon's come in its order (the latest message first), in the
 * daemons' order; a daemon that stops or restarts drops its list until the
 * new one loads.
 */
export function useAllSessions(daemons: Daemons): SessionView[] {
	const [lists, setLists] = useState<ReadonlyMap<string, SessionView[]>>(new Map());
	const keys = useRef(new Map<string, string | null>());
	keys.current = new Map((daemons ?? []).map((d) => [d.id, readyKey(d.state)]));
	const readyKeys = (daemons ?? []).map((d) => `${d.id}=${readyKey(d.state) ?? ""}`).join("|");

	// One coalesced loader per daemon, made on first use.
	const loaders = useRef(new Map<string, Coalesced>());
	const loaderFor = useCallback((daemonId: string) => {
		let loader = loaders.current.get(daemonId);
		if (!loader) {
			loader = coalesce(async () => {
				const asked = keys.current.get(daemonId);
				if (!asked) return;
				const res = await api.listAllSessions(daemonId);
				// An answer from a daemon that has since stopped or restarted is stale.
				if (res.ok && keys.current.get(daemonId) === asked) setLists((current) => new Map(current).set(daemonId, res.data.sessions));
			}, 250);
			loaders.current.set(daemonId, loader);
		}
		return loader;
	}, []);
	useEffect(() => () => loaders.current.forEach((l) => l.cancel()), []);

	// Like useSessions: a stopped or restarted daemon's list is dropped, not shown as current.
	const seen = useRef(new Map<string, string>());
	useEffect(() => {
		const now = new Map((daemons ?? []).flatMap((d) => {
			const key = readyKey(d.state);
			return key ? [[d.id, key] as const] : [];
		}));
		const started = [...now].filter(([id, key]) => seen.current.get(id) !== key).map(([id]) => id);
		const gone = [...seen.current.keys()].filter((id) => now.get(id) !== seen.current.get(id));
		seen.current = now;
		if (gone.length > 0 || started.length > 0) {
			setLists((current) => {
				const next = new Map(current);
				for (const id of [...gone, ...started]) next.delete(id);
				return next;
			});
		}
		for (const id of started) loaderFor(id)();
	}, [readyKeys, loaderFor]);

	useDaemonEvents((event) => {
		if (event.type.startsWith("session_") || event.type.startsWith("project_")) loaderFor(event.daemonId)();
	});

	const order = (daemons ?? []).map((d) => d.id).join("|");
	return useMemo(() => (order ? order.split("|") : []).flatMap((id) => lists.get(id) ?? []), [order, lists]);
}

type Coalesced = (() => void) & { cancel: () => void };

/** useCoalescedLoader outside a component: for loaders made on demand. */
function coalesce(load: () => Promise<void>, minGapMs: number): Coalesced {
	const s = { running: false, queued: false, lastStart: 0, timer: undefined as ReturnType<typeof setTimeout> | undefined };
	const run = async () => {
		s.timer = undefined;
		s.running = true;
		s.queued = false;
		s.lastStart = Date.now();
		try {
			await load();
		} finally {
			s.running = false;
			if (s.queued) schedule();
		}
	};
	const schedule = (() => {
		if (s.running) {
			s.queued = true;
			return;
		}
		if (s.timer !== undefined) return;
		const wait = Math.max(0, s.lastStart + minGapMs - Date.now());
		s.timer = setTimeout(() => void run(), wait);
	}) as Coalesced;
	schedule.cancel = () => {
		clearTimeout(s.timer);
		s.timer = undefined;
	};
	return schedule;
}

/** A chat's conversation (`sessionId` qualified), refreshed on its session's events. */
export function useConversation(sessionId: string, daemon: DaemonState): { conversation: ConversationSnapshot | null; error: string | null; refresh: () => void } {
	const [conversation, setConversation] = useState<ConversationSnapshot | null>(null);
	const [error, setError] = useState<string | null>(null);
	const daemonKey = readyKey(daemon);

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
 * Whether a project or chat (qualified id) is on a daemon on another machine.
 * Folders it names are on the server, so "Open in" and "Open folder" are
 * hidden then.
 */
export function isRemote(qualifiedId: string): boolean {
	return daemonOf(qualifiedId) !== LOCAL_DAEMON;
}

export interface BotsState {
	/** Every ready daemon's bots, in the daemons' order. */
	bots: Bot[];
	/** The daemons that have bots: ready, and not from before them. */
	hosts: string[];
	loaded: boolean;
}

/** Every daemon's bots, kept current by their own events and those of their chats. */
export function useBots(daemons: Daemons): BotsState {
	const [state, setState] = useState<BotsState>({ bots: [], hosts: [], loaded: false });
	const ready = useRef<string[]>([]);
	ready.current = (daemons ?? []).filter((d) => d.state.phase === "ready").map((d) => d.id);
	const readyKeys = (daemons ?? []).map((d) => `${d.id}=${readyKey(d.state) ?? ""}`).join("|");

	const refresh = useCoalescedLoader(async () => {
		const ids = ready.current;
		const lists = await Promise.all(ids.map((id) => api.listBots(id)));
		setState((before) => ({
			// One that did not answer this time keeps what it had.
			bots: ids.flatMap((id, i) => {
				const res = lists[i]!;
				return res.ok ? res.data.bots : res.status === 404 ? [] : before.bots.filter((b) => daemonOf(b.id) === id);
			}),
			hosts: ids.filter((_, i) => lists[i]!.ok),
			// Nothing to say about bots while no daemon is up.
			loaded: ids.length > 0,
		}));
	}, 250);

	useEffect(() => {
		if (daemons !== null) refresh();
	}, [readyKeys, refresh]);

	useDaemonEvents((event) => {
		if (event.type.startsWith("bot_") || (event.type.startsWith("session_") && event.sessionId && isBotSession(event.projectId, event.sessionId))) refresh();
	});

	return state;
}

/** A bot's tasks (`botId` qualified), oldest first, with what those at work are doing. */
export function useBotTasks(botId: string): BotTask[] {
	const [tasks, setTasks] = useState<BotTask[]>([]);
	const running = useRef<ReadonlySet<string>>(new Set());
	running.current = new Set(tasks.filter((t) => t.state === "running").map((t) => t.id));

	const refresh = useCoalescedLoader(async () => {
		const res = await api.listBotTasks(botId);
		if (res.ok) setTasks(res.data.tasks.reverse());
	}, 500);

	useEffect(() => refresh(), [botId, refresh]);

	useDaemonEvents((event) => {
		if (event.sessionId === botId ? event.type.startsWith("bot_") : event.sessionId !== undefined && running.current.has(event.sessionId)) refresh();
	});

	return tasks;
}

export interface BotMemoriesState {
	/** Null until they are here. */
	memories: BotMemory[] | null;
	error: string | null;
	refresh: () => void;
}

/** What a bot remembers, kept current while the bot itself changes it. */
export function useBotMemories(botId: string): BotMemoriesState {
	const [state, setState] = useState<Omit<BotMemoriesState, "refresh">>({ memories: null, error: null });
	const refresh = useCoalescedLoader(async () => {
		const res = await api.listBotMemories(botId);
		setState((s) => (res.ok ? { memories: res.data.memories, error: null } : { ...s, error: res.error.message }));
	}, 100);
	useEffect(() => refresh(), [botId, refresh]);
	useDaemonEvents((event) => {
		if (event.sessionId === botId && event.type === "bot_updated") refresh();
	});
	return { ...state, refresh };
}

export interface BotGrantsState {
	/** Null until they are here. */
	grants: BotGrant[] | null;
	error: string | null;
	refresh: () => void;
}

/** What a bot may do without asking. */
export function useBotGrants(botId: string): BotGrantsState {
	const [state, setState] = useState<Omit<BotGrantsState, "refresh">>({ grants: null, error: null });
	const refresh = useCoalescedLoader(async () => {
		const res = await api.listBotGrants(botId);
		setState((s) => (res.ok ? { grants: res.data.grants, error: null } : { ...s, error: res.error.message }));
	}, 100);
	useEffect(() => refresh(), [botId, refresh]);
	return { ...state, refresh };
}

export interface BotPluginsState {
	/** Null until they are here. */
	plugins: BotPlugin[] | null;
	error: string | null;
	refresh: () => void;
}

/** The plugins there are, and which of them a bot has. */
export function useBotPlugins(botId: string): BotPluginsState {
	const [state, setState] = useState<Omit<BotPluginsState, "refresh">>({ plugins: null, error: null });
	const refresh = useCoalescedLoader(async () => {
		const res = await api.listBotPlugins(botId);
		setState((s) => (res.ok ? { plugins: res.data.plugins, error: null } : { ...s, error: res.error.message }));
	}, 100);
	useEffect(() => refresh(), [botId, refresh]);
	return { ...state, refresh };
}

export interface SchedulesState {
	/** Every ready daemon's schedules, in the daemons' order, oldest first within each. */
	schedules: Schedule[];
	/** Each schedule's latest run, if it has run. */
	lastRuns: ReadonlyMap<string, ScheduleRun>;
	loaded: boolean;
	refresh: () => void;
}

/**
 * Every daemon's schedules and their latest runs, kept current by the
 * daemons' `schedule_*` events (and `project_*`: removing a project deletes
 * its schedules). A daemon that is not ready has none to show.
 */
export function useSchedules(daemons: Daemons): SchedulesState {
	const [state, setState] = useState<{ schedules: Schedule[]; lastRuns: ReadonlyMap<string, ScheduleRun>; loaded: boolean }>({ schedules: [], lastRuns: new Map(), loaded: false });
	const ready = useRef<string[]>([]);
	ready.current = (daemons ?? []).filter((d) => d.state.phase === "ready").map((d) => d.id);
	const readyKeys = (daemons ?? []).map((d) => `${d.id}=${readyKey(d.state) ?? ""}`).join("|");

	const refresh = useCoalescedLoader(async () => {
		const ids = ready.current;
		const lists = await Promise.all(ids.map((id) => api.listSchedules(id)));
		const schedules = lists.flatMap((res) => (res.ok ? res.data.schedules : []));
		// Asked for every schedule: a skipped run does not set lastRunAt.
		const runs = await Promise.all(schedules.map((s) => api.listScheduleRuns(s.id, 1)));
		const lastRuns = new Map<string, ScheduleRun>();
		runs.forEach((res, i) => {
			const run = res.ok ? res.data.runs[0] : undefined;
			if (run) lastRuns.set(schedules[i].id, run);
		});
		setState({ schedules, lastRuns, loaded: true });
	}, 250);

	useEffect(() => {
		if (daemons !== null) refresh();
	}, [readyKeys, refresh]);

	useDaemonEvents((event) => {
		if (event.type.startsWith("schedule_") || event.type === "project_removed") refresh();
	});

	return { ...state, refresh };
}
