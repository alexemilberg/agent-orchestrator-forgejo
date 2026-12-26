import {
	app,
	BrowserWindow,
	clipboard,
	dialog,
	ipcMain,
	Menu,
	nativeImage,
	nativeTheme,
	Notification,
	safeStorage,
	screen,
	shell,
	Tray,
	type IpcMainInvokeEvent,
	type MessageBoxOptions,
	type MessageBoxReturnValue,
} from "electron";
import { randomUUID } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { readFile, stat, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { APP_ID, DEV_APP_ID } from "./shared/app-id";
import { IPC, type ChangeEvent, type CloneEvent, type ConnectionChange, type ConnectionResult, type ConnectionsView, type SessionView } from "./shared/bridge";
import { LOCAL_DAEMON, splitQualified, validDaemonId } from "./shared/daemon-ids";
import { parseNotificationSettings, type ChatToOpen, type NotificationSettings } from "./shared/notifications";
import { validateOpenInRequest, validateTargetId, type OpenInResult } from "./shared/open-in";
import { ChatNotifier, type ChatNotice } from "./main/chat-notifier";
import { launchCommand } from "./main/launch-command";
import { readNativeAppIcon } from "./main/native-app-icon";
import { createOpenIn } from "./main/open-in";
import { chatWindowBounds, chatWindowQuery, validateChatWindowTarget, type ChatWindowTarget } from "./shared/chat-window";
import { DEFAULT_WINDOW_THEME, validateWindowTheme, type WindowTheme } from "./shared/window-theme";
import { browserWindowChrome, isWindowControl, validateWindowBounds, WINDOW_DEFAULT, WINDOW_MIN, type CursorPoint, type DesktopWindowState } from "./shared/window-chrome";
import { DaemonSupervisor } from "./main/daemon";
import { DaemonHub, FailedBackend, type DaemonSpec } from "./main/daemon-hub";
import { normalizeServerUrl, probeServer, RemoteDaemon, urlAddress } from "./main/remote";
import {
	connectionsView,
	findServer,
	isRenameOnly,
	LOCAL_LABEL,
	parseConnectionFile,
	planDaemons,
	removeServer,
	renameServer,
	savedToken,
	saveServer,
	serverNameError,
	setLocal,
	setServerEnabled,
	type ConnectionFile,
	type DaemonPlan,
	type Plan,
	type TokenCrypto,
} from "./main/connection-settings";
import { EventStream } from "./main/event-stream";
import { streamClone, validateCloneInput } from "./main/clone-stream";
import { AppUpdater } from "./main/updater";
import { closeAction, closeStep, countRunning, parseWindowFile, runningNote, type WindowFile } from "./main/window-close";
import { isCloseAction, type CloseSettings } from "./shared/window-close";
import { earlierStateRoot, resolveDaemonBinary, resolveDaemonHome, resolveUserDataDir, stateRoot, validateClipboardText, validateDaemonRequest, validateOpenPath } from "./main/daemon-protocol";

declare const MAIN_WINDOW_VITE_DEV_SERVER_URL: string | undefined;
declare const MAIN_WINDOW_VITE_NAME: string;

/** The daemon binary this app runs: built, bundled, or ORC_BIN. */
function daemonBinary(): { path: string } | { error: string } {
	return resolveDaemonBinary({
		env: process.env,
		platform: process.platform,
		isPackaged: app.isPackaged,
		appPath: app.getAppPath(),
		resourcesPath: process.resourcesPath,
		exists: existsSync,
	});
}

/**
 * Earlier builds kept their state in ~/.ao/rust. Moves it to ~/.orc (and fixes
 * the chats' paths, worktrees and transcripts) before anything below creates
 * ~/.orc, or quits saying why it could not.
 */
function moveEarlierState(): void {
	const home = os.homedir();
	if (existsSync(stateRoot(home)) || !existsSync(earlierStateRoot(home))) return;
	const binary = daemonBinary();
	let reason: string;
	if ("error" in binary) {
		reason = binary.error;
	} else {
		try {
			execFileSync(binary.path, ["move-home"], { stdio: ["ignore", "pipe", "pipe"], encoding: "utf8" });
			return;
		} catch (err) {
			const stderr = (err as { stderr?: string }).stderr?.trim();
			reason = stderr || String(err);
		}
	}
	dialog.showErrorBox("orc could not move its data", `orc keeps its data in ${stateRoot(home)} now, and could not move it there from ${earlierStateRoot(home)}.\n\n${reason}`);
	// At once: the code below would create ~/.orc, and the next start would then
	// skip the move.
	process.exit(1);
}

moveEarlierState();

// Pin all Electron-owned state (Chromium cache, cookies, storage, crash dumps)
// under ~/.orc, never the OS default app-data folder (see CLAUDE.md). Must run
// before the app is ready. Development gets its own profile so it can run
// beside a packaged build.
app.setName("orc");
if (process.platform === "win32") app.setAppUserModelId(app.isPackaged ? APP_ID : DEV_APP_ID);
app.setPath("userData", resolveUserDataDir(process.env, os.homedir(), app.isPackaged));

/** Quitting is agreed: nothing is running, the user said yes, or there is nothing to ask about. */
let quitConfirmed = false;
/** The daemons are being stopped; the app quits once they have. */
let quitting = false;

if (!app.requestSingleInstanceLock()) {
	quitNow();
}

/** The full app: sidebar and every page. */
let mainWindow: BrowserWindow | null = null;
/** Chats opened in windows of their own, by session id. Opening one again brings its window forward. */
const chatWindows = new Map<string, BrowserWindow>();
/** Every window this app made. Only these may call the IPC handlers. */
const appWindows = new Set<BrowserWindow>();

/** Sends to every open window: each one shows the same daemons. */
function broadcast(channel: string, payload: unknown): void {
	for (const win of appWindows) {
		if (!win.isDestroyed()) win.webContents.send(channel, payload);
	}
}

// Live changes from each daemon, forwarded to every window with the
// daemon's id, so the renderer knows whose project or chat changed.
const eventStreams = new Map<string, EventStream>();
/** Each server's address, by daemon id: editing a saved server keeps its id. */
const serverUrls = new Map<string, string>();

function stopEventStreams(): void {
	for (const stream of eventStreams.values()) stream.stop();
}

// The daemons in use: this app's own and the servers' (Settings → Servers).
const daemons = new DaemonHub({
	onState: (id, state, ready) => {
		if (state.remote) {
			const before = serverUrls.get(id);
			serverUrls.set(id, state.remote.url);
			// Another server's chats: what was shown and watched is not theirs.
			if (before !== undefined && before !== state.remote.url) notifier.removeDaemon(id);
		}
		let stream = eventStreams.get(id);
		if (!ready) {
			stream?.stop();
			return;
		}
		if (!stream) {
			stream = new EventStream({
				onEvent: (raw: ChangeEvent) => {
					const event = { ...raw, daemonId: id };
					broadcast(IPC.event, event);
					notifier.onEvent(event);
				},
			});
			eventStreams.set(id, stream);
		}
		// The address goes into the source: another server under the same id starts again from its head.
		// This computer's daemon has a new port each start but the same history, so what it
		// recorded while restarting (turns it cut off) is replayed.
		stream.start(ready.baseUrl, ready.token, id === LOCAL_DAEMON ? id : `${id} ${ready.baseUrl}`);
	},
	onRemoved: (id) => {
		eventStreams.get(id)?.stop();
		eventStreams.delete(id);
		serverUrls.delete(id);
		notifier.removeDaemon(id);
	},
	onList: (list) => broadcast(IPC.daemonsChanged, list),
});

/** Under userData, which is pinned under ~/.orc. */
function notificationsFile(): string {
	return path.join(app.getPath("userData"), "notifications.json");
}

let notificationSettings: NotificationSettings = readNotificationSettings();

function readNotificationSettings(): NotificationSettings {
	try {
		return parseNotificationSettings(JSON.parse(readFileSync(notificationsFile(), "utf8")));
	} catch {
		return parseNotificationSettings(null);
	}
}

/** The notification each chat has up, by qualified id. Held here: a collected one loses its click. */
const notifications = new Map<string, Notification>();

function dismissNotification(sessionId: string): void {
	const shown = notifications.get(sessionId);
	notifications.delete(sessionId);
	shown?.close();
}

function showNotification({ chat, open = chat, title, body, silent }: ChatNotice): void {
	dismissNotification(chat.sessionId);
	if (!Notification.isSupported()) return;
	const notification = new Notification({ title, body, silent, icon: process.platform === "linux" ? windowIconPath() : undefined });
	notifications.set(chat.sessionId, notification);
	notification.on("click", () => {
		notifier.seen(chat.sessionId);
		showChat(open);
	});
	notification.on("failed", (_event, error) => console.error("[notifications] could not show", error));
	notification.show();
}

const notifier = new ChatNotifier({
	settings: () => notificationSettings,
	focused: () => BrowserWindow.getFocusedWindow() !== null,
	get: async (daemonId, requestPath) => {
		const res = await daemons.request(daemonId, { method: "GET", path: requestPath });
		return res.ok ? res.body : null;
	},
	show: showNotification,
	dismiss: dismissNotification,
});

/** The chat a clicked notification asks for, until the main window takes it. */
let chatToOpen: ChatToOpen | null = null;

/** The chat each window shows, as its page reported. */
const shownChats = new WeakMap<BrowserWindow, string | null>();

/** Takes back the notification of the chat `win` shows, once the user has it in front of them. */
function noteSeenChat(win: BrowserWindow): void {
	// About to show another chat: the one on screen was not what the user came for.
	if (win === mainWindow && chatToOpen) return;
	const sessionId = shownChats.get(win);
	if (sessionId && !win.isDestroyed() && win.isFocused()) notifier.seen(sessionId);
}

/** Brings a chat forward: its own window if it has one, else the main window (opened again if closed). */
function showChat(chat: ChatToOpen): void {
	const own = chatWindows.get(chat.sessionId);
	if (own && !own.isDestroyed()) {
		bringForward(own);
		return;
	}
	chatToOpen = chat;
	if (mainWindow && !mainWindow.isDestroyed()) {
		bringForward(mainWindow);
		// One still loading misses this, and asks once it has loaded.
		mainWindow.webContents.send(IPC.chatToOpen);
	} else {
		createMainWindow();
	}
}

/** Under userData, which is pinned under ~/.orc. */
function connectionFilePath(): string {
	return path.join(app.getPath("userData"), "connection.json");
}

/** The server token's encryption: the OS keychain through safeStorage (usable once the app is ready). */
const tokenCrypto: TokenCrypto = {
	available: () => safeStorage.isEncryptionAvailable(),
	encrypt: (text) => safeStorage.encryptString(text).toString("base64"),
	decrypt: (stored) => safeStorage.decryptString(Buffer.from(stored, "base64")),
};

function readConnectionFile(): ConnectionFile {
	try {
		return parseConnectionFile(readFileSync(connectionFilePath(), "utf8"));
	} catch {
		return parseConnectionFile(null);
	}
}

async function writeConnectionFile(file: ConnectionFile): Promise<void> {
	// Owner-only: it may hold a token that could not be encrypted.
	await writeFile(connectionFilePath(), `${JSON.stringify(file, null, 2)}\n`, { mode: 0o600 });
}

/** The daemons in use, once the app is ready. */
let plan: Plan = { daemons: [], fromEnv: false };

/** How the app names a daemon: this computer, the server's saved name, or its `host:port`. */
function daemonLabel(daemon: DaemonPlan): string {
	if (daemon.kind === "local") return LOCAL_LABEL;
	if (daemon.name) return daemon.name;
	if (!daemon.url) return "ORC_REMOTE_URL";
	try {
		return urlAddress(daemon.url);
	} catch {
		return daemon.url;
	}
}

function daemonSpec(daemon: DaemonPlan): DaemonSpec {
	const label = daemonLabel(daemon);
	switch (daemon.kind) {
		case "local":
			return {
				id: daemon.id,
				label,
				key: "local",
				make: (onState) =>
					new DaemonSupervisor({
						home: resolveDaemonHome(process.env, os.homedir(), app.isPackaged),
						resolveBinary: daemonBinary,
						onState,
					}),
			};
		case "remote":
			return {
				id: daemon.id,
				label,
				key: `remote ${daemon.url} ${daemon.token}`,
				make: (onState) => new RemoteDaemon({ url: daemon.url, token: daemon.token, appVersion: app.getVersion(), onState }),
			};
		case "failed":
			return {
				id: daemon.id,
				label,
				key: `failed ${daemon.url} ${daemon.message}`,
				make: () => new FailedBackend({ phase: "failed", message: daemon.message, reason: "unauthorized", remote: { url: daemon.url } }),
			};
	}
}

/** Connects to the saved (or environment's) daemons: new ones start, dropped ones stop, the rest keep running. */
function applyConnections(): Promise<void> {
	plan = planDaemons(readConnectionFile(), process.env, tokenCrypto);
	return daemons.sync(plan.daemons.map(daemonSpec));
}

// Updates from this repository's orc-v* releases. ORC_RELEASE_REPO is baked in
// at build time (vite.main.config.ts); without it the updater stays off.
const updater = new AppUpdater({
	repo: process.env.ORC_RELEASE_REPO ?? "",
	root: stateRoot(os.homedir()),
	onState: (state) => {
		broadcast(IPC.updateState, state);
		refreshTray();
	},
	// The update replaces orcd, so the daemon (and its chats) stop first.
	beforeInstall: async () => {
		quitConfirmed = true;
		stopEventStreams();
		await daemons.stopAll();
	},
});

/** The app window that sent `event`. Anything else (another page, a frame) is refused. */
function senderWindow(event: IpcMainInvokeEvent): BrowserWindow {
	const win = BrowserWindow.fromWebContents(event.sender);
	if (!win || win.isDestroyed() || !appWindows.has(win) || win.webContents !== event.sender) throw new Error("forbidden");
	return win;
}

/** A daemon id from the renderer: one the app is connected to, or null. */
function connectedDaemon(raw: unknown): string | null {
	return validDaemonId(raw) && daemons.has(raw) ? raw : null;
}

ipcMain.handle(IPC.daemonsGet, (event) => {
	senderWindow(event);
	return daemons.list();
});

ipcMain.handle(IPC.restart, async (event, raw: unknown) => {
	senderWindow(event);
	const id = connectedDaemon(raw);
	if (id) await daemons.restart(id);
});

ipcMain.handle(IPC.connectionsGet, (event): ConnectionsView => {
	senderWindow(event);
	return connectionsView(readConnectionFile(), plan);
});

/**
 * Changes which daemons the app connects to. A server is saved (and
 * connected to) only once it answers with the token; one that cannot be
 * reached or refuses the token is not, and the message says why.
 */
ipcMain.handle(IPC.connectionsUpdate, async (event, raw: unknown): Promise<ConnectionResult> => {
	senderWindow(event);
	if (plan.fromEnv) {
		return { ok: false, message: "ORC_REMOTE_URL chose the server for this run; start orc without it to change servers here." };
	}
	const change = raw as Partial<ConnectionChange> | null;
	const file = readConnectionFile();
	const apply = async (next: ConnectionFile, version?: string): Promise<ConnectionResult> => {
		await writeConnectionFile(next);
		await applyConnections();
		return { ok: true, ...(version ? { version } : {}) };
	};
	switch (change?.kind) {
		case "local":
			return apply(setLocal(file, change.enabled === true));
		case "server-enabled": {
			const next = typeof change.id === "string" ? setServerEnabled(file, change.id, change.enabled === true) : null;
			return next ? apply(next) : { ok: false, message: "That server is not saved any more." };
		}
		case "remove-server":
			return typeof change.id === "string" ? apply(removeServer(file, change.id)) : { ok: false, message: "That server is not saved any more." };
		case "save-server": {
			if (typeof change.url !== "string") return { ok: false, message: "Enter the server's address." };
			const id = typeof change.id === "string" ? change.id : undefined;
			const url = normalizeServerUrl(change.url);
			if (!url.ok) return { ok: false, message: url.reason };
			const typed = typeof change.token === "string" ? change.token.trim() : "";
			const name = typeof change.name === "string" ? change.name : undefined;
			const input = { id, url: url.url, token: typed, name };
			if (isRenameOnly(file, input, tokenCrypto)) {
				const renamed = renameServer(file, id!, name);
				return "error" in renamed ? { ok: false, message: renamed.error } : apply(renamed.file);
			}
			// A name that cannot be saved fails before the server is tried.
			const nameError = name === undefined ? null : serverNameError(file, name, findServer(file, url.url, id)?.id);
			if (nameError) return { ok: false, message: nameError };
			const token = typed || savedToken(file, url.url, tokenCrypto, id);
			if (!token) return { ok: false, message: "Enter this computer's token for the server." };
			const probe = await probeServer(url.url, token);
			if (!probe.ok) return { ok: false, message: probe.message, detail: probe.detail };
			const saved = saveServer(file, { id, url: url.url, token, name }, tokenCrypto, () => randomUUID());
			if ("error" in saved) return { ok: false, message: saved.error };
			return apply(saved.file, probe.info.version);
		}
		default:
			return { ok: false, message: "Unknown connection change." };
	}
});

ipcMain.handle(IPC.notificationsGet, (event) => {
	senderWindow(event);
	return notificationSettings;
});

// One change after another, each on top of the last: two windows can have Settings open.
let savingNotifications: Promise<unknown> = Promise.resolve();

ipcMain.handle(IPC.notificationsUpdate, (event, raw: unknown): Promise<NotificationSettings> => {
	senderWindow(event);
	const saved = savingNotifications.then(async () => {
		const next = parseNotificationSettings(raw, notificationSettings);
		await writeFile(notificationsFile(), `${JSON.stringify(next, null, 2)}\n`);
		return (notificationSettings = next);
	});
	savingNotifications = saved.catch(() => {});
	return saved;
});

ipcMain.handle(IPC.shownChat, (event, raw: unknown) => {
	const win = senderWindow(event);
	shownChats.set(win, typeof raw === "string" ? raw : null);
	noteSeenChat(win);
});

ipcMain.handle(IPC.takeChatToOpen, (event) => {
	if (senderWindow(event) !== mainWindow) return null;
	const chat = chatToOpen;
	chatToOpen = null;
	return chat;
});

ipcMain.handle(IPC.systemLocale, (event) => {
	senderWindow(event);
	return app.getSystemLocale();
});

ipcMain.handle(IPC.updateGetState, (event) => {
	senderWindow(event);
	return updater.getState();
});

ipcMain.handle(IPC.updateCheck, async (event) => {
	senderWindow(event);
	await updater.check();
});

ipcMain.handle(IPC.updateInstall, (event) => {
	senderWindow(event);
	return updater.install();
});

ipcMain.handle(IPC.request, (event, rawDaemon: unknown, raw: unknown) => {
	senderWindow(event);
	const checked = validateDaemonRequest(raw);
	if (!checked.ok) {
		return { status: 400, ok: false, body: { error: "bad_request", code: "INVALID_BRIDGE_REQUEST", message: checked.reason } };
	}
	if (!validDaemonId(rawDaemon)) {
		return { status: 400, ok: false, body: { error: "bad_request", code: "INVALID_BRIDGE_REQUEST", message: "daemon id is invalid" } };
	}
	return daemons.request(rawDaemon, checked.req);
});

// Clones: the daemon's progress stream, followed here and forwarded to the
// window that started it. A window that closes cancels its clones.
const clones = new Map<string, { abort: AbortController; win: BrowserWindow }>();

ipcMain.handle(IPC.cloneStart, (event, rawDaemon: unknown, raw: unknown): string => {
	const win = senderWindow(event);
	const checked = validateCloneInput(raw);
	if (!checked.ok) throw new Error(checked.reason);
	const daemonId = connectedDaemon(rawDaemon);
	const ready = daemonId ? daemons.connection(daemonId) : null;
	const cloneId = randomUUID();
	const send = (frame: CloneEvent) => {
		if (!win.isDestroyed()) win.webContents.send(IPC.cloneEvent, cloneId, frame);
	};
	if (!ready) {
		// After the id is back with the renderer, so it is listening for it.
		setTimeout(() => send({ error: { error: "unavailable", code: "DAEMON_NOT_READY", message: "The daemon is not connected." } }), 0);
		return cloneId;
	}
	const abort = new AbortController();
	clones.set(cloneId, { abort, win });
	win.once("closed", () => abort.abort());
	void streamClone(ready.baseUrl, ready.token, checked.input, abort.signal, send).finally(() => clones.delete(cloneId));
	return cloneId;
});

ipcMain.handle(IPC.cloneCancel, (event, raw: unknown) => {
	const win = senderWindow(event);
	const clone = typeof raw === "string" ? clones.get(raw) : undefined;
	if (clone && clone.win === win) clone.abort.abort();
});

/** Refused for a server's folders: they are on its disk, not this one. */
const REMOTE_ONLY_HERE = "This works only with the daemon on this computer: the folder is on the server.";

// Only for this computer's daemon: the renderer asks only when adding a project to it.
ipcMain.handle(IPC.pickFolder, async (event) => {
	const win = senderWindow(event);
	const result = await dialog.showOpenDialog(win, { title: "Add project", properties: ["openDirectory"] });
	return result.canceled ? null : (result.filePaths[0] ?? null);
});

ipcMain.handle(IPC.openPath, async (event, rawDaemon: unknown, raw: unknown) => {
	senderWindow(event);
	if (rawDaemon !== LOCAL_DAEMON) return { ok: false, message: REMOTE_ONLY_HERE };
	const checked = validateOpenPath(raw);
	if (!checked.ok) return { ok: false, message: checked.reason };
	const error = await shell.openPath(checked.path);
	return error ? { ok: false, message: error } : { ok: true };
});

// "Open in": the chat's worktree in an editor, the file manager or a terminal.
// The renderer names a chat; the folder comes from the daemon, never from it.
const openIn = createOpenIn({
	platform: process.platform,
	env: process.env,
	homeDir: os.homedir(),
	// An editor that is itself an Electron app must not inherit run-as-node.
	launch: (command, args, cwd) => launchCommand(command, args, cwd, { env: launchEnv() }),
	openDirectory: async (dir) => {
		const error = await shell.openPath(dir);
		if (error) throw new Error(error);
	},
	readPreference: async () => (await readOpenInSettings()).preferredId ?? null,
	writePreference: (id) => updateOpenInSettings({ preferredId: id }),
	readTerminalPreference: async () => (await readOpenInSettings()).terminalId ?? null,
	writeTerminalPreference: (id) => updateOpenInSettings({ terminalId: id }),
	readIcon: (appPath) =>
		readNativeAppIcon(appPath, {
			platform: process.platform,
			cacheDir: path.join(app.getPath("userData"), "app-icons"),
			fileIcon: async (file) => (await app.getFileIcon(file, { size: "normal" })).toDataURL(),
		}),
	logError: (message, error) => console.error(`[open-in] ${message}`, error),
});

/** Under userData, which is pinned under ~/.orc. */
function themeFile(): string {
	return path.join(app.getPath("userData"), "theme.json");
}

/**
 * The renderer's theme, kept here too: localStorage is out of reach before a
 * window loads, and a new window must open on the right background.
 */
let windowTheme: WindowTheme = readWindowTheme();

function readWindowTheme(): WindowTheme {
	try {
		return validateWindowTheme(JSON.parse(readFileSync(themeFile(), "utf8"))) ?? DEFAULT_WINDOW_THEME;
	} catch {
		return DEFAULT_WINDOW_THEME;
	}
}

nativeTheme.themeSource = windowTheme.mode;

ipcMain.handle(IPC.themeSet, async (event, raw: unknown) => {
	senderWindow(event);
	const theme = validateWindowTheme(raw);
	if (!theme) return;
	nativeTheme.themeSource = theme.mode;
	for (const win of appWindows) {
		if (!win.isDestroyed()) win.setBackgroundColor(theme.background);
	}
	if (theme.mode === windowTheme.mode && theme.background === windowTheme.background) return;
	windowTheme = theme;
	await writeFile(themeFile(), `${JSON.stringify(theme, null, 2)}\n`).catch((error: unknown) => console.error("[theme] could not save", error));
});

/** Under userData, which is pinned under ~/.orc. */
function openInSettingsFile(): string {
	return path.join(app.getPath("userData"), "open-in.json");
}

interface OpenInSettings {
	preferredId?: string;
	terminalId?: string;
}

async function readOpenInSettings(): Promise<OpenInSettings> {
	try {
		const raw = JSON.parse(await readFile(openInSettingsFile(), "utf8")) as Record<string, unknown>;
		const settings: OpenInSettings = {};
		if (typeof raw.preferredId === "string") settings.preferredId = raw.preferredId;
		if (typeof raw.terminalId === "string") settings.terminalId = raw.terminalId;
		return settings;
	} catch {
		return {};
	}
}

async function updateOpenInSettings(change: OpenInSettings): Promise<void> {
	const next = { ...(await readOpenInSettings()), ...change };
	await writeFile(openInSettingsFile(), `${JSON.stringify(next, null, 2)}\n`);
}

function launchEnv(): NodeJS.ProcessEnv {
	const env = { ...process.env };
	delete env.ELECTRON_RUN_AS_NODE;
	return env;
}

/** The chat's worktree folder, from this computer's daemon. */
async function sessionWorktree(sessionId: string): Promise<string> {
	const res = await daemons.request(LOCAL_DAEMON, { method: "GET", path: `/api/v1/sessions/${encodeURIComponent(sessionId)}` });
	if (!res.ok) {
		const message = (res.body as { message?: unknown } | null)?.message;
		throw new Error(typeof message === "string" && message ? message : "The chat could not be found.");
	}
	const session = (res.body as { session?: SessionView } | null)?.session;
	const dir = session?.workspacePath ?? session?.workspace?.path;
	if (!dir || session?.workspace?.state === "removed") throw new Error("This chat has no worktree any more.");
	if (!path.isAbsolute(dir) || !(await stat(dir).then((s) => s.isDirectory(), () => false))) throw new Error("The worktree folder is gone.");
	return dir;
}

ipcMain.handle(IPC.openTargets, (event) => {
	senderWindow(event);
	return openIn.list();
});

ipcMain.handle(IPC.openSessionIn, async (event, raw: unknown): Promise<OpenInResult> => {
	senderWindow(event);
	const checked = validateOpenInRequest(raw);
	if (!checked.ok) return { ok: false, message: checked.reason };
	// The chat's id is qualified: only this computer's daemon's worktrees are on this disk.
	const chat = splitQualified(checked.sessionId);
	if (!chat || chat.daemonId !== LOCAL_DAEMON) return { ok: false, message: REMOTE_ONLY_HERE };
	try {
		const dir = await sessionWorktree(chat.id);
		return { ok: true, target: await openIn.open(checked.targetId, dir) };
	} catch (error) {
		return { ok: false, message: error instanceof Error ? error.message : String(error) };
	}
});

/** The two "Open in" choices Settings makes: the button's app and the terminal editors' terminal. */
for (const [channel, apply] of [
	[IPC.openInTerminal, (id: string) => openIn.setTerminal(id)],
	[IPC.openInDefault, (id: string) => openIn.setPreferred(id)],
] as const) {
	ipcMain.handle(channel, async (event, raw: unknown): Promise<{ ok: true } | { ok: false; message: string }> => {
		senderWindow(event);
		const id = validateTargetId(raw);
		if (!id) return { ok: false, message: "app id is invalid" };
		try {
			await apply(id);
			return { ok: true };
		} catch (error) {
			return { ok: false, message: error instanceof Error ? error.message : String(error) };
		}
	});
}

// The native clipboard, not `navigator.clipboard`: that needs the document
// focused and a permission the renderer cannot prompt for.
ipcMain.handle(IPC.copyText, (event, raw: unknown) => {
	senderWindow(event);
	const checked = validateClipboardText(raw);
	if (!checked.ok) return false;
	clipboard.writeText(checked.text);
	return true;
});

// Window controls act on the window that asked.
ipcMain.handle(IPC.windowGetState, (event) => windowState(senderWindow(event)));

ipcMain.handle(IPC.windowControl, (event, raw: unknown) => {
	const win = senderWindow(event);
	if (!isWindowControl(raw)) return false;
	if (raw === "minimize") win.minimize();
	else if (raw === "toggle-maximize") {
		if (win.isMaximized()) win.unmaximize();
		else win.maximize();
	} else win.close();
	return true;
});

ipcMain.handle(IPC.windowGetBounds, (event) => {
	const bounds = senderWindow(event).getBounds();
	return { x: bounds.x, y: bounds.y, width: bounds.width, height: bounds.height };
});

ipcMain.handle(IPC.windowSetBounds, (event, raw: unknown) => {
	const win = senderWindow(event);
	if (win.isMaximized() || win.isFullScreen()) return false;
	const bounds = validateWindowBounds(raw);
	if (!bounds) return false;
	win.setBounds(bounds);
	return true;
});

/** Windows the user is moving right now (see createAppWindow). */
const movingWindows = new WeakSet<BrowserWindow>();

/**
 * Wayland gives an app neither its window's place on screen nor the pointer
 * outside it, so a cursor point there would be made up.
 */
const cursorPointKnown = !(process.platform === "linux" && (process.env.XDG_SESSION_TYPE === "wayland" || process.env.WAYLAND_DISPLAY));

// The pointer relative to the page, for the peeks: over a drag region the
// page gets no pointer events, so it cannot see it there.
ipcMain.handle(IPC.windowCursorPoint, (event): CursorPoint | null => {
	if (!cursorPointKnown) return null;
	const win = senderWindow(event);
	const cursor = screen.getCursorScreenPoint();
	const content = win.getContentBounds();
	const zoom = event.sender.getZoomFactor();
	return { x: (cursor.x - content.x) / zoom, y: (cursor.y - content.y) / zoom, moving: movingWindows.has(win) };
});

ipcMain.handle(IPC.windowOpenChat, (event, raw: unknown) => {
	const from = senderWindow(event);
	const target = validateChatWindowTarget(raw);
	if (!target) return false;
	openChatWindow(target, from);
	return true;
});

ipcMain.handle(IPC.windowGetChatWindows, (event) => {
	senderWindow(event);
	return [...chatWindows.keys()];
});

/** Tells every window which chats have windows of their own, so the sidebar counts them as on screen. */
function publishChatWindows(): void {
	broadcast(IPC.windowChatWindows, [...chatWindows.keys()]);
}

function devServerUrl(): string | undefined {
	return typeof MAIN_WINDOW_VITE_DEV_SERVER_URL !== "undefined" && MAIN_WINDOW_VITE_DEV_SERVER_URL
		? MAIN_WINDOW_VITE_DEV_SERVER_URL
		: undefined;
}

function windowState(win: BrowserWindow): DesktopWindowState {
	return { maximized: win.isMaximized(), fullScreen: win.isFullScreen() };
}

/**
 * The window and taskbar icon on Windows and Linux, and the Dock icon when
 * running unpackaged on macOS; the tray shows it too. A development run reads
 * the icon marked DEV (scripts/make-dev-icons.ps1) from `assets/` beside the
 * build output (`.vite/build`); a packaged app reads the copy of the plain one
 * Forge put in Resources.
 */
function windowIconPath(): string | undefined {
	const extension = process.platform === "win32" ? "ico" : "png";
	const candidate = app.isPackaged
		? path.join(process.resourcesPath, `icon.${extension}`)
		: path.join(__dirname, "../../assets", `icon-dev.${extension}`);
	return existsSync(candidate) ? candidate : undefined;
}

/**
 * A window showing the renderer: the main app, or one chat when `query`
 * names it. Every window gets the same frame, guards and preload.
 */
function createAppWindow(options: { bounds: { x?: number; y?: number; width: number; height: number }; query?: Record<string, string> }): BrowserWindow {
	const win = new BrowserWindow({
		...options.bounds,
		icon: windowIconPath(),
		minWidth: WINDOW_MIN.width,
		minHeight: WINDOW_MIN.height,
		title: "orc",
		backgroundColor: windowTheme.background,
		show: false,
		// The renderer paints the border and header. macOS keeps its traffic
		// lights in that header; Windows and Linux drop the system title bar
		// and keep a thick frame so the window can still be resized.
		...browserWindowChrome(process.platform),
		webPreferences: {
			preload: path.join(__dirname, "preload.js"),
			contextIsolation: true,
			sandbox: true,
			nodeIntegration: false,
		},
	});
	appWindows.add(win);

	const publishState = () => {
		if (!win.isDestroyed()) win.webContents.send(IPC.windowState, windowState(win));
	};
	win.once("ready-to-show", () => win.show());
	win.on("maximize", publishState);
	win.on("unmaximize", publishState);
	win.on("enter-full-screen", publishState);
	win.on("leave-full-screen", publishState);
	if (process.platform !== "darwin") win.setMenuBarVisibility(false);
	win.on("close", (event) => onWindowClose(event, win));
	win.on("closed", () => appWindows.delete(win));
	win.on("focus", () => noteSeenChat(win));
	win.on("show", () => inTray.delete(win));
	// A move by the user (a drag by a drag region, Windows and macOS) runs
	// from `will-move` to `moved`; the title bar's peek holds off meanwhile.
	win.on("will-move", () => movingWindows.add(win));
	win.on("moved", () => movingWindows.delete(win));

	// The window shows only the app. Links to the web open in the browser.
	win.webContents.setWindowOpenHandler(({ url }) => {
		if (url.startsWith("https://")) void shell.openExternal(url);
		return { action: "deny" };
	});
	win.webContents.on("will-navigate", (event, url) => {
		const dev = devServerUrl();
		if (dev && url.startsWith(dev)) return;
		event.preventDefault();
	});

	const dev = devServerUrl();
	if (dev) {
		const url = new URL(dev);
		for (const [key, value] of Object.entries(options.query ?? {})) url.searchParams.set(key, value);
		void win.loadURL(url.toString());
	} else {
		void win.loadFile(path.join(__dirname, `../renderer/${MAIN_WINDOW_VITE_NAME}/index.html`), { query: options.query });
	}
	return win;
}

function createMainWindow(): void {
	const win = createAppWindow({ bounds: { width: WINDOW_DEFAULT.width, height: WINDOW_DEFAULT.height } });
	mainWindow = win;
	win.on("closed", () => {
		if (mainWindow === win) mainWindow = null;
	});
}

function bringForward(win: BrowserWindow): void {
	if (win.isMinimized()) win.restore();
	win.show();
	win.focus();
}

/** Opens `target` in its own window, centred on the screen of the window it came from. */
function openChatWindow(target: ChatWindowTarget, from: BrowserWindow): void {
	const existing = chatWindows.get(target.sessionId);
	if (existing && !existing.isDestroyed()) {
		bringForward(existing);
		return;
	}
	const area = screen.getDisplayMatching(from.getBounds()).workArea;
	const win = createAppWindow({ bounds: chatWindowBounds(area), query: chatWindowQuery(target) });
	chatWindows.set(target.sessionId, win);
	publishChatWindows();
	win.on("closed", () => {
		if (chatWindows.get(target.sessionId) !== win) return;
		chatWindows.delete(target.sessionId);
		publishChatWindows();
	});
}

/** The main window, brought forward; made again if it was closed. */
function showMainWindow(): void {
	if (mainWindow && !mainWindow.isDestroyed()) bringForward(mainWindow);
	else createMainWindow();
}

// ── Closing, the tray and quitting ──────────────────────────────────────────

/** Under userData, which is pinned under ~/.orc. */
function windowFilePath(): string {
	return path.join(app.getPath("userData"), "window.json");
}

let windowFile: WindowFile = readWindowFile();

function readWindowFile(): WindowFile {
	try {
		return parseWindowFile(readFileSync(windowFilePath(), "utf8"));
	} catch {
		return {};
	}
}

/** Applies the change for this run even when it cannot be saved; false then. */
async function updateWindowFile(change: WindowFile): Promise<boolean> {
	windowFile = { ...windowFile, ...change };
	try {
		await writeFile(windowFilePath(), `${JSON.stringify(windowFile, null, 2)}\n`);
		return true;
	} catch (error) {
		console.error("[window] could not save", error);
		return false;
	}
}

ipcMain.handle(IPC.closeGet, (event): CloseSettings => {
	senderWindow(event);
	return { action: closeAction(windowFile, process.platform), trayAvailable: tray !== null };
});

ipcMain.handle(IPC.closeSet, (event, raw: unknown) => {
	senderWindow(event);
	return isCloseAction(raw) ? updateWindowFile({ closeAction: raw }) : false;
});

/** Held here: a tray icon that is garbage collected disappears. Null when it could not be made. */
let tray: Tray | null = null;

function createTray(): void {
	const iconPath = windowIconPath();
	if (!iconPath) return;
	try {
		// Windows picks a size from the .ico; elsewhere the full-size .png is scaled down.
		const size = process.platform === "darwin" ? 18 : 32;
		tray = new Tray(process.platform === "win32" ? iconPath : nativeImage.createFromPath(iconPath).resize({ width: size, height: size }));
	} catch (error) {
		console.error("[tray] could not be made", error);
		return;
	}
	refreshTray();
	// macOS opens the menu on a click.
	if (process.platform !== "darwin") tray.on("click", showMainWindow);
	tray.on("balloon-click", showMainWindow);
}

/**
 * The tray's menu and tooltip. They offer a downloaded update: in the tray the
 * app seldom quits, which is when an update otherwise installs.
 */
function refreshTray(): void {
	if (!tray) return;
	const updateReady = updater.getState().phase === "ready";
	tray.setToolTip(updateReady ? "orc: update ready" : "orc");
	tray.setContextMenu(
		Menu.buildFromTemplate([
			{ label: "Open orc", click: showMainWindow },
			{ label: "New chat", click: newChatFromTray },
			{ type: "separator" },
			...(updateReady ? [{ label: "Restart to update", click: () => void requestUpdate() }] : []),
			{ label: "Quit orc", click: () => app.quit() },
		]),
	);
}

/** Set until the main window takes it: one opened for this is not listening yet. */
let newChatAsked = false;

function newChatFromTray(): void {
	newChatAsked = true;
	showMainWindow();
	mainWindow?.webContents.send(IPC.newChat);
}

ipcMain.handle(IPC.newChatTake, (event) => {
	if (senderWindow(event) !== mainWindow) return false;
	const asked = newChatAsked;
	newChatAsked = false;
	return asked;
});

/** Says once that closing the window did not quit the app. */
function showTrayNotice(): void {
	if (windowFile.trayNoticeShown) return;
	void updateWindowFile({ trayNoticeShown: true });
	const title = "orc is still running";
	const body = "Chats and schedules carry on. Open or quit orc from its tray icon, or change this in Settings.";
	if (process.platform === "win32") {
		tray?.displayBalloon({ title, content: body, iconType: "info" });
	} else if (Notification.isSupported()) {
		const notice = new Notification({ title, body });
		notice.on("click", showMainWindow);
		notice.show();
	}
}

/** How many chats quitting would stop: this computer's only, as a server's run on without the app. */
async function runningChats(): Promise<number> {
	const answer = daemons.request(LOCAL_DAEMON, { method: "GET", path: "/api/v1/sessions" }).then(
		(res) => (res.ok ? countRunning((res.body as { sessions?: SessionView[] } | null)?.sessions ?? []) : 0),
		() => 0,
	);
	// A daemon that does not answer must not keep the app from quitting.
	return Promise.race([answer, new Promise<number>((resolve) => setTimeout(() => resolve(0), 2_000))]);
}

/** One question at a time, however often the user closes or quits meanwhile. */
let asking = false;

async function askOnce(ask: () => Promise<void>): Promise<void> {
	if (asking || quitting) return;
	asking = true;
	try {
		await ask();
	} catch (error) {
		console.error("[window] could not ask", error);
	} finally {
		asking = false;
	}
}

/** A message box over `parent` when it is on screen, else on its own (from the tray, or over a minimised window). */
function ask(parent: BrowserWindow | null, options: MessageBoxOptions): Promise<MessageBoxReturnValue> {
	return parent && !parent.isDestroyed() && parent.isVisible() && !parent.isMinimized() ? dialog.showMessageBox(parent, options) : dialog.showMessageBox(options);
}

/** Whether to go on with something that stops this computer's chats; asks only when some are running. */
async function confirmStop(parent: BrowserWindow | null, text: { title: string; detail: string; button: string }): Promise<boolean> {
	const running = runningNote(await runningChats());
	if (!running) return true;
	const { response } = await ask(parent, {
		type: "warning",
		title: text.title,
		message: running,
		detail: text.detail,
		buttons: [text.button, "Cancel"],
		defaultId: 1,
		cancelId: 1,
		noLink: true,
	});
	return response === 0;
}

/** Quits without asking. */
function quitNow(): void {
	quitConfirmed = true;
	app.quit();
}

/** Quits, first asking when that would stop running chats. */
function requestQuit(parent: BrowserWindow | null = BrowserWindow.getFocusedWindow() ?? mainWindow): Promise<void> {
	return askOnce(async () => {
		if (await confirmStop(parent, { title: "Quit orc?", detail: "Quitting orc stops what they are doing.", button: "Quit orc" })) quitNow();
	});
}

/** The tray's "Restart to update". It asks as quitting does: from the tray, running chats are out of sight. */
function requestUpdate(): Promise<void> {
	return askOnce(async () => {
		const text = { title: "Restart orc to update?", detail: "Restarting orc stops what they are doing.", button: "Restart" };
		if (await confirmStop(BrowserWindow.getFocusedWindow() ?? mainWindow, text)) await updater.install();
	});
}

/** Windows hidden to the tray, until they show again. */
const inTray = new WeakSet<BrowserWindow>();
/** Windows on their way out: still in `appWindows` until their `closed` event. */
const closing = new WeakSet<BrowserWindow>();

function hideToTray(win: BrowserWindow): void {
	const hide = () => {
		if (win.isDestroyed()) return;
		inTray.add(win);
		win.hide();
	};
	// Hidden in full screen, a macOS window would leave its Space behind, black.
	if (process.platform === "darwin" && win.isFullScreen()) {
		win.once("leave-full-screen", hide);
		win.setFullScreen(false);
	} else hide();
}

/** The "Ask every time" question. It names the running chats itself, so quitting from it asks nothing more. */
function askHowToClose(win: BrowserWindow): Promise<void> {
	return askOnce(async () => {
		const running = runningNote(await runningChats());
		const { response, checkboxChecked } = await ask(win, {
			type: "question",
			title: "Close orc",
			message: "Keep orc running in the tray?",
			detail: `${running ? `${running} ` : ""}In the tray, chats and schedules carry on. Quitting stops them.`,
			buttons: ["Keep running", "Quit orc", "Cancel"],
			defaultId: 0,
			cancelId: 2,
			noLink: true,
			checkboxLabel: "Remember my choice",
		});
		if (response === 2) return;
		if (checkboxChecked) await updateWindowFile({ closeAction: response === 0 ? "tray" : "quit" });
		if (response === 1) quitNow();
		else if (!win.isDestroyed()) hideToTray(win);
	});
}

/** The user closes a window: by its button, Alt+F4 or the taskbar. */
function onWindowClose(event: { preventDefault(): void }, win: BrowserWindow): void {
	if (quitting) return;
	const last = [...appWindows].every((other) => other === win || other.isDestroyed() || closing.has(other) || inTray.has(other));
	const step = closeStep({ main: win === mainWindow, last }, closeAction(windowFile, process.platform), tray !== null);
	if (step === "close") {
		closing.add(win);
		return;
	}
	event.preventDefault();
	if (step === "quit") void requestQuit(win);
	else if (step === "ask") void askHowToClose(win);
	else {
		hideToTray(win);
		showTrayNotice();
	}
}

app.on("second-instance", showMainWindow);

app.whenReady().then(() => {
	// A packaged macOS app takes its Dock icon from the bundle.
	if (process.platform === "darwin" && !app.isPackaged) {
		const iconPath = windowIconPath();
		if (iconPath) app.dock?.setIcon(nativeImage.createFromPath(iconPath));
	}
	// Told to stop by the system or a terminal: a question could go unseen and hold it up.
	if (process.platform !== "win32") {
		for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"] as const) process.on(signal, quitNow);
	}
	createTray();
	void applyConnections();
	createMainWindow();
	updater.start();
	app.on("activate", () => {
		if (!BrowserWindow.getAllWindows().some((win) => win.isVisible())) showMainWindow();
	});
});

// The app runs on without windows only while its tray icon can bring one back;
// quitting is decided as a window closes (onWindowClose). Without this
// listener Electron would quit here.
app.on("window-all-closed", () => {
	if (!tray && process.platform !== "darwin") app.quit();
});

// Every way to quit comes through here (the tray, the app menu, the Dock), so
// this is where it asks about running chats. Then the daemon stops before the
// app does. If this is skipped (a crash), the daemon still stops: its stdin
// pipe closes when this process exits.
app.on("before-quit", (event) => {
	if (quitting) return;
	event.preventDefault();
	if (!quitConfirmed) {
		void requestQuit();
		return;
	}
	quitting = true;
	updater.stop();
	stopEventStreams();
	// Nothing is left to answer a click on them.
	for (const sessionId of [...notifications.keys()]) dismissNotification(sessionId);
	void daemons.stopAll().finally(() => app.quit());
});
