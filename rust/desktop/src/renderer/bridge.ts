import type { OrcBridge, ChangeEvent, DaemonRequest, DaemonResponse, DaemonState, Project, UpdatePhase, UpdateState } from "../shared/bridge";
import { chatWindowQuery } from "../shared/chat-window";
import type { OpenTarget } from "../shared/open-in";
import type { DesktopWindowState } from "../shared/window-chrome";
import { createPreviewChats } from "./preview-chats";

/**
 * The main-process bridge. In development the renderer can also be opened in
 * a plain browser (Vite's dev server) to look at the UI; it then uses a fake
 * bridge with an in-memory daemon. `?daemon=starting|ready|failed` picks the
 * daemon state and `?projects=0` starts with no projects.
 */
export function getBridge(): OrcBridge {
	if (window.orc) return window.orc;
	if (import.meta.env.DEV) return (preview ??= previewBridge());
	throw new Error("The desktop bridge is missing.");
}

let preview: OrcBridge | undefined;

function previewBridge(): OrcBridge {
	const params = new URLSearchParams(window.location.search);
	const which = params.get("daemon") ?? "ready";
	const home = "/home/me/.orc/dev";
	const state: DaemonState =
		which === "starting"
			? { phase: "starting" }
			: which === "failed"
				? {
						phase: "failed",
						message: "The daemon exited before it was ready (code 1).",
						detail: `orcd: orcd is already running for ${home} (pid 4242, port 3301)`,
					}
				: { phase: "ready", pid: 4242, port: 51234, version: "0.1.0", home };

	const projects = new Map<string, Project>();
	const seed = (id: string, repo: string, defaultBranch: string, folderMissing = false) =>
		projects.set(id, { id, name: id, kind: "single_repo", path: `/home/me/code/${id}`, repo, defaultBranch, folderMissing, agent: "claude-code" });
	if (params.get("projects") !== "0") {
		seed("orc", "git@github.com:me/orc.git", "main");
		seed("website", "", "auto");
		seed("old-experiment", "", "auto", true);
	}
	let seq = 0;
	let picks = 0;
	let desktopWindow: DesktopWindowState = { maximized: false, fullScreen: false };
	const windowListeners = new Set<(state: DesktopWindowState) => void>();
	const listeners = new Set<(e: ChangeEvent) => void>();
	const emit = (type: string, projectId: string, sessionId?: string) => {
		const event: ChangeEvent = { seq: ++seq, projectId, sessionId, type, payload: { projectId, sessionId }, createdAt: new Date().toISOString() };
		setTimeout(() => listeners.forEach((l) => l(event)), 50);
	};
	const reply = <T,>(status: number, body: unknown): DaemonResponse<T> => ({ status, ok: status < 400, body: body as T });
	const chats = createPreviewChats((type, projectId, sessionId) => emit(type, projectId, sessionId));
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

	return {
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
		getDaemonState: async () => state,
		onDaemonState: () => () => {},
		restartDaemon: async () => {},
		onDaemonEvent: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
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
		request: async <T,>(req: DaemonRequest): Promise<DaemonResponse<T>> => {
			await new Promise((r) => setTimeout(r, 120));
			const chat = chats.handle(req);
			if (chat) return chat as DaemonResponse<T>;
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
			if (req.path === "/api/v1/daemon") {
				return reply(200, { service: "orcd", version: "0.1.0", pid: 4242, startedAt: new Date().toISOString(), home, dataDir: `${home}/data` });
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
		},
	};
}
