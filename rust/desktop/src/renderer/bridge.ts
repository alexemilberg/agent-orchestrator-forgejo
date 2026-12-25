import type { OrcBridge, ChangeEvent, CloneEvent, ConnectionsView, DaemonInfo, DaemonRequest, DaemonResponse, DaemonState, Project, UpdatePhase, UpdateState } from "../shared/bridge";
import { LOCAL_DAEMON } from "../shared/daemon-ids";
import { chatWindowQuery } from "../shared/chat-window";
import { DEFAULT_NOTIFICATIONS } from "../shared/notifications";
import type { OpenTarget } from "../shared/open-in";
import type { DesktopWindowState } from "../shared/window-chrome";
import type { CloseAction } from "../shared/window-close";
import { createPreviewBots } from "./preview-bots";
import { createPreviewChats } from "./preview-chats";
import { createPreviewSchedules } from "./preview-schedules";

/**
 * The main-process bridge. In development the renderer can also be opened in
 * a plain browser (Vite's dev server) to look at the UI; it then uses a fake
 * bridge with in-memory daemons. `?daemon=starting|ready|failed` picks the
 * daemon state, `?projects=0` starts with no projects, and `?servers=1` adds
 * a second daemon (a server with projects of its own) beside the first.
 * `?bots=0` starts without bots.
 */
export function getBridge(): OrcBridge {
	if (window.orc) return window.orc;
	if (import.meta.env.DEV) return (preview ??= previewBridge());
	throw new Error("The desktop bridge is missing.");
}

let preview: OrcBridge | undefined;

function previewBridge(): OrcBridge {
	const params = new URLSearchParams(window.location.search);
	let closeAction: CloseAction = "tray";
	const which = params.get("daemon") ?? "ready";
	const home = "/home/me/.orc/dev";
	// `?daemon=remote` (a server, one minor version behind) and `?daemon=unauthorized` show the server states.
	const server = { url: "http://192.168.1.50:3301" };
	const state: DaemonState =
		which === "starting"
			? { phase: "starting" }
			: which === "failed"
				? {
						phase: "failed",
						message: "The daemon exited before it was ready (code 1).",
						detail: `orcd: orcd is already running for ${home} (pid 4242, port 3301)`,
					}
				: which === "unauthorized"
					? { phase: "failed", message: "The server refused this computer's token.", detail: "Make a new one on the server with `orcd token create <name>`.", remote: server, reason: "unauthorized" }
					: which === "remote"
						? { phase: "ready", pid: 7, port: 3301, version: "0.16.0", home: "/data", address: "192.168.1.50:3301", remote: server, versionMismatch: { app: "0.17.0", daemon: "0.16.0" } }
						: { phase: "ready", pid: 4242, port: 51234, version: "0.1.0", home, address: "127.0.0.1:51234" };

	let seq = 0;
	let picks = 0;
	let clonesStarted = 0;
	const cloneTimers = new Map<string, ReturnType<typeof setTimeout>[]>();
	const cloneListeners = new Set<(cloneId: string, event: CloneEvent) => void>();
	let desktopWindow: DesktopWindowState = { maximized: false, fullScreen: false };
	const windowListeners = new Set<(state: DesktopWindowState) => void>();
	const listeners = new Set<(e: ChangeEvent) => void>();
	const reply = <T,>(status: number, body: unknown): DaemonResponse<T> => ({ status, ok: status < 400, body: body as T });

	/** One in-memory daemon: its projects (and, for the first, a seeded chat), answering requests. */
	const fakeDaemon = (daemonId: string, seeds: [id: string, repo: string, defaultBranch: string, folderMissing?: boolean][]) => {
		const emit = (type: string, projectId: string, sessionId?: string) => {
			const event: ChangeEvent = { daemonId, seq: ++seq, projectId, sessionId, type, payload: { projectId, sessionId }, createdAt: new Date().toISOString() };
			setTimeout(() => listeners.forEach((l) => l(event)), 50);
		};
		const projects = new Map<string, Project>();
		for (const [id, repo, defaultBranch, folderMissing = false] of seeds) {
			projects.set(id, { id, name: id, kind: "single_repo", path: `/home/me/code/${id}`, repo, defaultBranch, folderMissing, agent: "claude-code" });
		}
		const chats = createPreviewChats((type, projectId, sessionId) => emit(type, projectId, sessionId));
		const bots = createPreviewBots((type, sessionId) => emit(type, "", sessionId), chats, daemonId !== "box" && params.get("bots") !== "0");
		const schedules = createPreviewSchedules((type, projectId) => emit(type, projectId), seeds.filter((s) => !s[3]).map(([id]) => id), daemonId !== "box" && params.get("bots") !== "0");
		return (req: DaemonRequest): DaemonResponse => {
			const bot = bots.handle(req);
			if (bot) return bot;
			const chat = chats.handle(req);
			if (chat) return chat as DaemonResponse;
			const schedule = schedules.handle(req);
			if (schedule) return schedule;
			const id = decodeURIComponent(req.path.split("/")[4] ?? "");
			if (req.path.split("?")[0] === "/api/v1/agents/accounts") {
				// A Pro plan part-way through its session and most of its week.
				const at = (hours: number) => new Date(Date.now() + hours * 3_600_000).toISOString();
				return reply(200, {
					accounts: [
						{
							id: "device-claude",
							provider: "claude",
							device: true,
							kind: "subscription",
							default: true,
							signedIn: true,
							loggedIn: true,
							plan: "pro",
							limits: {
								fetchedAt: new Date().toISOString(),
								windows: [
									{ id: "five_hour", label: "Session (5h)", usedPercent: 17, resetsAt: at(4.77), durationMinutes: 300 },
									{ id: "seven_day", label: "Weekly", usedPercent: 82, resetsAt: at(33.6), durationMinutes: 10080 },
								],
							},
						},
					],
				});
			}
			if (req.path.startsWith("/api/v1/fs/dirs")) {
				// A small fixed tree; `code` holds two repositories.
				const at = new URLSearchParams(req.path.split("?")[1] ?? "").get("path") ?? "/home/me";
				const tree: Record<string, { name: string; gitRepo?: boolean }[]> = {
					"/": [{ name: "home" }, { name: "srv" }],
					"/home": [{ name: "me" }],
					"/home/me": [{ name: "code" }, { name: "notes" }],
					"/home/me/code": [{ name: "orc", gitRepo: true }, { name: "website", gitRepo: true }, { name: "scratch" }],
				};
				const entries = tree[at];
				if (!entries) return reply(200, { path: at, parent: at.replace(/\/[^/]+$/, "") || "/", entries: [] });
				const parent = at === "/" ? "/" : at.replace(/\/[^/]+$/, "") || "/";
				return reply(200, { path: at, parent, entries: entries.map((e) => ({ name: e.name, path: `${at === "/" ? "" : at}/${e.name}`, gitRepo: e.gitRepo === true })) });
			}
			if (req.path === "/api/v1/projects/clone/cleanup") return reply(204, null);
			if (req.path === "/api/v1/daemon") {
				return reply(200, { service: "orcd", version: "0.1.0", pid: 4242, startedAt: new Date().toISOString(), home, dataDir: `${home}/data`, features: ["firstMessageAttachments", "bots"] });
			}
			if (req.path === "/api/v1/projects" && req.method === "GET") {
				const list = [...projects.values()]
					.sort((a, b) => a.id.localeCompare(b.id))
					.map(({ id, name, path, kind, folderMissing }) => ({ id, name, path, kind, folderMissing, sessionPrefix: id.slice(0, 12) }));
				return reply(200, { projects: list });
			}
			if (req.path === "/api/v1/projects" && req.method === "POST") {
				const path = String((req.body as { path?: string })?.path ?? "");
				if (path.endsWith("empty-folder")) {
					return reply(400, {
						error: "bad_request",
						code: "PROJECT_UNBORN",
						message: "orc needs a Git repository with an initial commit before it can create agent workspaces.",
						details: { path, suggestedFix: 'Run `git commit --allow-empty -m "initial commit"` in this folder, then try again.' },
					});
				}
				const newId = path.split("/").pop() ?? "project";
				const existing = [...projects.values()].find((p) => p.path === path);
				if (existing) {
					return reply(409, {
						error: "conflict",
						code: "PATH_ALREADY_REGISTERED",
						message: "A project at this path is already registered",
						details: { existingProjectId: existing.id },
					});
				}
				const project: Project = { id: newId, name: newId, kind: "single_repo", path, repo: "", defaultBranch: "auto", folderMissing: false, agent: "claude-code" };
				projects.set(newId, project);
				emit("project_created", newId);
				return reply(201, { project });
			}
			const project = projects.get(id);
			if (!project) return reply(404, { error: "not_found", code: "PROJECT_NOT_FOUND", message: "Unknown project" });
			if (req.method === "DELETE") {
				projects.delete(id);
				emit("project_removed", id);
				return reply(200, { projectId: id, removedStorageDir: false });
			}
			return reply(200, { status: "ok", project });
		};
	};

	// The first daemon is this computer's (or, with `?daemon=remote|unauthorized`, a server);
	// `?servers=1` adds a ready server with projects of its own.
	const firstId = state.remote ? "srv" : LOCAL_DAEMON;
	const daemons: DaemonInfo[] = [{ id: firstId, label: state.remote ? "192.168.1.50:3301" : "This computer", state }];
	const fakes = new Map<string, (req: DaemonRequest) => DaemonResponse>();
	fakes.set(
		firstId,
		fakeDaemon(
			firstId,
			params.get("projects") === "0"
				? []
				: [
						["orc", "git@github.com:me/orc.git", "main"],
						["website", "", "auto"],
						["old-experiment", "", "auto", true],
					],
		),
	);
	if (params.get("servers") === "1") {
		daemons.push({ id: "box", label: "buildbox:3301", state: { phase: "ready", pid: 9, port: 3301, version: "0.1.0", home: "/srv/orc", address: "buildbox:3301", remote: { url: "http://buildbox:3301" } } });
		fakes.set("box", fakeDaemon("box", [["orc", "git@github.com:me/orc.git", "main"], ["infra", "git@github.com:me/infra.git", "main"]]));
	}
	let connection: ConnectionsView = {
		local: !state.remote,
		servers: daemons.filter((d) => d.state.remote).map((d) => ({ id: d.id, url: d.state.remote!.url, hasToken: true, enabled: true })),
	};
	// No icons, so the fallbacks show. Opening in Zed fails, to show that error.
	const openTargets: OpenTarget[] = [
		{ id: "vscode", name: "VS Code", kind: "editor" },
		{ id: "cursor", name: "Cursor", kind: "editor" },
		{ id: "zed", name: "Zed", kind: "editor" },
		{ id: "neovim", name: "Neovim", kind: "editor", inTerminal: true },
		{ id: "file-manager", name: "File Explorer", kind: "file_manager" },
		{ id: "windows-terminal", name: "Windows Terminal", kind: "terminal", runsEditors: true },
		{ id: "kitty", name: "kitty", kind: "terminal", runsEditors: true },
	];
	let preferredOpenTarget: string | null = null;
	let openInTerminal = "windows-terminal";

	// `?update=` picks the updater's state: idle (default), checking,
	// downloading, ready, error or unsupported. Checking for updates from idle
	// plays a download through to ready.
	const current = "0.2.0";
	const updatePhases: Record<string, UpdatePhase> = {
		idle: { phase: "idle" },
		checking: { phase: "checking" },
		downloading: { phase: "downloading", version: "0.3.0", percent: 42 },
		ready: { phase: "ready", version: "0.3.0" },
		error: { phase: "error", message: "GitHub answered 503 for the release list" },
		unsupported: { phase: "unsupported" },
	};
	let update: UpdateState = { current, ...(updatePhases[params.get("update") ?? "idle"] ?? updatePhases.idle) };
	const updateListeners = new Set<(state: UpdateState) => void>();
	const setUpdate = (next: UpdatePhase) => {
		update = { current, ...next };
		updateListeners.forEach((l) => l(update));
	};

	let notifications = DEFAULT_NOTIFICATIONS;

	return {
		getNotificationSettings: async () => notifications,
		updateNotificationSettings: async (change) => (notifications = { ...notifications, ...change }),
		setShownChat: async () => {},
		takeChatToOpen: async () => null,
		getSystemLocale: async () => navigator.language,
		onChatToOpen: () => () => {},
		getUpdateState: async () => update,
		onUpdateState: (listener) => {
			updateListeners.add(listener);
			return () => updateListeners.delete(listener);
		},
		checkForUpdates: async () => {
			if (update.phase === "unsupported" || update.phase === "downloading" || update.phase === "ready") return;
			setUpdate({ phase: "checking" });
			await new Promise((resolve) => setTimeout(resolve, 900));
			for (let percent = 0; percent <= 100; percent += 20) {
				setUpdate({ phase: "downloading", version: "0.3.0", percent });
				await new Promise((resolve) => setTimeout(resolve, 400));
			}
			setUpdate({ phase: "ready", version: "0.3.0" });
		},
		installUpdate: async () => false,
		setWindowTheme: async () => {},
		getDaemons: async () => daemons,
		onDaemons: () => () => {},
		restartDaemon: async () => {},
		getConnections: async () => connection,
		// Settings changes are remembered, but the preview's daemons stay as they started.
		updateConnections: async (change) => {
			await new Promise((r) => setTimeout(r, 400));
			switch (change.kind) {
				case "local":
					connection = { ...connection, local: change.enabled };
					return { ok: true };
				case "server-enabled":
					connection = { ...connection, servers: connection.servers.map((s) => (s.id === change.id ? { ...s, enabled: change.enabled } : s)) };
					return { ok: true };
				case "remove-server":
					connection = { ...connection, servers: connection.servers.filter((s) => s.id !== change.id) };
					return { ok: true };
				case "save-server": {
					// A token of "bad" shows the refusal.
					if (change.token === "bad") return { ok: false, message: "The server refused this computer's token.", detail: "Make a new one on the server with `orcd token create <name>`." };
					const id = change.id ?? `preview-${connection.servers.length + 1}`;
					const saved = { id, url: change.url, hasToken: true, enabled: true };
					connection = { ...connection, servers: change.id ? connection.servers.map((s) => (s.id === id ? saved : s)) : [...connection.servers, saved] };
					return { ok: true, version: "0.17.0" };
				}
			}
		},
		onDaemonEvent: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		// A clone plays git's steps over about three seconds; a URL with "fail" in it ends in an error.
		startClone: async (_daemonId, input) => {
			const cloneId = `clone-${++clonesStarted}`;
			const name = input.remoteUrl.replace(/\.git$/, "").split(/[/:]/).pop() || "repo";
			const steps = [
				{ phase: "enumerating_objects", percent: null },
				...[10, 35, 60, 85, 100].map((percent) => ({ phase: "receiving_objects", percent })),
				{ phase: "resolving_deltas", percent: 100 },
				{ phase: "updating_files", percent: 100 },
			];
			const timers: ReturnType<typeof setTimeout>[] = [];
			const send = (event: CloneEvent) => cloneListeners.forEach((l) => l(cloneId, event));
			steps.forEach((step, i) => timers.push(setTimeout(() => send({ progress: { ...step, attempt: 1 } }), 300 * (i + 1))));
			timers.push(
				setTimeout(
					() =>
						input.remoteUrl.includes("fail")
							? send({ error: { error: "bad_request", code: "GIT_CLONE_FAILED", message: "Could not clone this repository. Check the URL, the server's Git credentials, and its network connection." } })
							: send({ result: { path: `${input.destinationParent ?? `${home}/repos`}/${name}`, remoteUrl: input.remoteUrl, preparationId: "preview" } }),
					300 * (steps.length + 1),
				),
			);
			cloneTimers.set(cloneId, timers);
			return cloneId;
		},
		cancelClone: async (cloneId) => {
			cloneTimers.get(cloneId)?.forEach(clearTimeout);
			cloneTimers.delete(cloneId);
		},
		onCloneEvent: (listener) => {
			cloneListeners.add(listener);
			return () => cloneListeners.delete(listener);
		},
		pickFolder: async () => {
			picks += 1;
			// Every third pick is a folder with no commits, to show that error.
			return picks % 3 === 0 ? "/home/me/code/empty-folder" : `/home/me/code/new-project-${picks}`;
		},
		openPath: async () => ({ ok: false, message: "Opening a folder needs the desktop app." }),
		copyText: (text) => navigator.clipboard.writeText(text).then(() => true, () => false),
		// `?editors=0` leaves only the file manager and a terminal.
		getOpenTargets: async () => ({
			targets: params.get("editors") === "0" ? openTargets.filter((t) => t.kind !== "editor") : openTargets,
			preferredId: preferredOpenTarget,
			terminalId: openInTerminal,
		}),
		setOpenInDefault: async (targetId) => {
			preferredOpenTarget = targetId;
			return { ok: true };
		},
		setOpenInTerminal: async (terminalId) => {
			openInTerminal = terminalId;
			return { ok: true };
		},
		openSessionIn: async (_sessionId, targetId) => {
			await new Promise((r) => setTimeout(r, 300));
			const target = openTargets.find((t) => t.id === (targetId ?? preferredOpenTarget ?? "vscode"));
			if (!target) return { ok: false, message: "That app is not installed any more." };
			if (target.id === "zed") return { ok: false, message: "Could not open Zed: launcher exited with code 1." };
			preferredOpenTarget = target.id;
			return { ok: true, target };
		},
		platform: typeof navigator === "undefined" ? "win32" : navigator.platform,
		getWindowState: async () => desktopWindow,
		onWindowState: (listener) => {
			windowListeners.add(listener);
			return () => windowListeners.delete(listener);
		},
		windowControl: async (action) => {
			if (action === "toggle-maximize") {
				desktopWindow = { ...desktopWindow, maximized: !desktopWindow.maximized };
				windowListeners.forEach((listener) => listener(desktopWindow));
			}
			return true;
		},
		getWindowBounds: async () => ({ x: 0, y: 0, width: 1100, height: 720 }),
		setWindowBounds: async () => true,
		getCursorPoint: async () => null,
		getCloseSettings: async () => ({ action: closeAction, trayAvailable: params.get("tray") !== "0" }),
		setCloseAction: async (action) => {
			closeAction = action;
			return true;
		},
		onNewChat: () => () => {},
		takeNewChat: async () => false,
		// A browser tab with the chat route. Its in-memory daemon starts fresh,
		// so only the seeded chat is there.
		openChatWindow: async (target) => {
			const query = new URLSearchParams(window.location.search);
			for (const [key, value] of Object.entries(chatWindowQuery(target))) query.set(key, value);
			return window.open(`${window.location.pathname}?${query}`, "_blank") !== null;
		},
		// Browser tabs cannot see each other, so the preview has no chat windows to report.
		getChatWindows: async () => [],
		onChatWindows: () => () => {},
		request: async <T,>(daemonId: string, req: DaemonRequest): Promise<DaemonResponse<T>> => {
			await new Promise((r) => setTimeout(r, 120));
			const daemon = fakes.get(daemonId);
			if (!daemon) return reply(503, { error: "unavailable", code: "DAEMON_NOT_READY", message: "That daemon is not connected to this app any more." });
			return daemon(req) as DaemonResponse<T>;
		},
	};
}
