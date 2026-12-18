import { app, BrowserWindow, clipboard, dialog, ipcMain, nativeImage, nativeTheme, safeStorage, screen, shell, type IpcMainInvokeEvent } from "electron";
import { randomUUID } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { readFile, stat, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { APP_ID } from "./shared/app-id";
import { IPC, type ChangeEvent, type CloneEvent, type ConnectionChoice, type ConnectionResult, type ConnectionView, type DaemonState, type SessionView } from "./shared/bridge";
import { validateOpenInRequest, validateTargetId, type OpenInResult } from "./shared/open-in";
import { launchCommand } from "./main/launch-command";
import { readNativeAppIcon } from "./main/native-app-icon";
import { createOpenIn } from "./main/open-in";
import { chatWindowBounds, chatWindowQuery, validateChatWindowTarget, type ChatWindowTarget } from "./shared/chat-window";
import { DEFAULT_WINDOW_THEME, validateWindowTheme, type WindowTheme } from "./shared/window-theme";
import { browserWindowChrome, isWindowControl, validateWindowBounds, WINDOW_DEFAULT, WINDOW_MIN, type CursorPoint, type DesktopWindowState } from "./shared/window-chrome";
import { DaemonSupervisor } from "./main/daemon";
import { DaemonHub, FailedBackend, type DaemonBackend } from "./main/daemon-hub";
import { normalizeServerUrl, probeServer, RemoteDaemon } from "./main/remote";
import { chooseLocal, chooseServer, connectionView, parseConnectionFile, resolveConnection, savedToken, type Connection, type ConnectionFile, type TokenCrypto } from "./main/connection-settings";
import { EventStream } from "./main/event-stream";
import { streamClone, validateCloneInput } from "./main/clone-stream";
import { AppUpdater } from "./main/updater";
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
if (process.platform === "win32") app.setAppUserModelId(APP_ID);
app.setPath("userData", resolveUserDataDir(process.env, os.homedir(), app.isPackaged));

if (!app.requestSingleInstanceLock()) {
	app.quit();
}

/** The full app: sidebar and every page. */
let mainWindow: BrowserWindow | null = null;
/** Chats opened in windows of their own, by session id. Opening one again brings its window forward. */
const chatWindows = new Map<string, BrowserWindow>();
/** Every window this app made. Only these may call the IPC handlers. */
const appWindows = new Set<BrowserWindow>();

/** Sends to every open window: each one shows the same daemon. */
function broadcast(channel: string, payload: unknown): void {
	for (const win of appWindows) {
		if (!win.isDestroyed()) win.webContents.send(channel, payload);
	}
}

// Live changes from the daemon, forwarded to every window.
const events = new EventStream({
	onEvent: (event: ChangeEvent) => broadcast(IPC.event, event),
});

// The daemon in use: this app's own, or a server's (Settings → Server).
const daemon = new DaemonHub((state: DaemonState, ready) => {
	broadcast(IPC.stateChanged, state);
	if (ready) events.start(ready.baseUrl, ready.token, ready.source);
	else events.stop();
});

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

/** The connection in use, once the app is ready. */
let connection: Connection = { mode: "local" };

function localBackend(onState: (state: DaemonState) => void): DaemonBackend {
	return new DaemonSupervisor({
		home: resolveDaemonHome(process.env, os.homedir(), app.isPackaged),
		resolveBinary: daemonBinary,
		onState,
	});
}

/** Starts using the saved (or environment's) connection. */
function applyConnection(): Promise<void> {
	const resolved = resolveConnection(readConnectionFile(), process.env, tokenCrypto);
	if ("error" in resolved) {
		connection = { mode: "remote", url: "", token: "", fromEnv: false };
		return daemon.use(() => new FailedBackend({ phase: "failed", message: resolved.error, reason: "unauthorized", remote: { url: "" } }), "remote:invalid");
	}
	connection = resolved;
	if (resolved.mode === "local") return daemon.use(localBackend, "local");
	return daemon.use(
		(onState) => new RemoteDaemon({ url: resolved.url, token: resolved.token, appVersion: app.getVersion(), onState }),
		resolved.url,
	);
}

// Updates from this repository's orc-v* releases. ORC_RELEASE_REPO is baked in
// at build time (vite.main.config.ts); without it the updater stays off.
const updater = new AppUpdater({
	repo: process.env.ORC_RELEASE_REPO ?? "",
	root: stateRoot(os.homedir()),
	onState: (state) => broadcast(IPC.updateState, state),
	// The update replaces orcd, so the daemon (and its chats) stop first.
	beforeInstall: async () => {
		events.stop();
		await daemon.stop();
	},
});

/** The app window that sent `event`. Anything else (another page, a frame) is refused. */
function senderWindow(event: IpcMainInvokeEvent): BrowserWindow {
	const win = BrowserWindow.fromWebContents(event.sender);
	if (!win || win.isDestroyed() || !appWindows.has(win) || win.webContents !== event.sender) throw new Error("forbidden");
	return win;
}

ipcMain.handle(IPC.getState, (event) => {
	senderWindow(event);
	return daemon.getState();
});

ipcMain.handle(IPC.restart, async (event) => {
	senderWindow(event);
	await daemon.restart();
});

ipcMain.handle(IPC.connectionGet, (event): ConnectionView => {
	senderWindow(event);
	return connectionView(readConnectionFile(), connection);
});

/**
 * Switches to this computer's daemon, or to a server once it answers with
 * the token. A server that cannot be reached or refuses the token is not
 * switched to; the message says why.
 */
ipcMain.handle(IPC.connectionSet, async (event, raw: unknown): Promise<ConnectionResult> => {
	senderWindow(event);
	if (connection.mode === "remote" && connection.fromEnv) {
		return { ok: false, message: "ORC_REMOTE_URL chose the server for this run; start orc without it to change servers here." };
	}
	const choice = raw as Partial<ConnectionChoice> | null;
	const file = readConnectionFile();
	if (choice?.mode === "local") {
		await writeConnectionFile(chooseLocal(file));
		await applyConnection();
		return { ok: true };
	}
	if (choice?.mode !== "remote" || typeof choice.url !== "string") return { ok: false, message: "Choose this computer or a server." };
	const url = normalizeServerUrl(choice.url);
	if (!url.ok) return { ok: false, message: url.reason };
	const token = typeof choice.token === "string" && choice.token.trim() ? choice.token.trim() : savedToken(file, url.url, tokenCrypto);
	if (!token) return { ok: false, message: "Enter this computer's token for the server." };
	const probe = await probeServer(url.url, token);
	if (!probe.ok) return { ok: false, message: probe.message, detail: probe.detail };
	const next = chooseServer(file, url.url, token, tokenCrypto, () => randomUUID());
	if ("error" in next) return { ok: false, message: next.error };
	await writeConnectionFile(next);
	await applyConnection();
	return { ok: true, version: probe.info.version };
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

ipcMain.handle(IPC.request, (event, raw: unknown) => {
	senderWindow(event);
	const checked = validateDaemonRequest(raw);
	if (!checked.ok) {
		return { status: 400, ok: false, body: { error: "bad_request", code: "INVALID_BRIDGE_REQUEST", message: checked.reason } };
	}
	return daemon.request(checked.req);
});

// Clones: the daemon's progress stream, followed here and forwarded to the
// window that started it. A window that closes cancels its clones.
const clones = new Map<string, { abort: AbortController; win: BrowserWindow }>();

ipcMain.handle(IPC.cloneStart, (event, raw: unknown): string => {
	const win = senderWindow(event);
	const checked = validateCloneInput(raw);
	if (!checked.ok) throw new Error(checked.reason);
	const ready = daemon.connection();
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

/** Refused while the app uses a server: the folders they name are on its disk, not this one. */
const REMOTE_ONLY_HERE = "This works only with the daemon on this computer: the folder is on the server.";

ipcMain.handle(IPC.pickFolder, async (event) => {
	const win = senderWindow(event);
	if (daemon.isRemote()) return null;
	const result = await dialog.showOpenDialog(win, { title: "Add project", properties: ["openDirectory"] });
	return result.canceled ? null : (result.filePaths[0] ?? null);
});

ipcMain.handle(IPC.openPath, async (event, raw: unknown) => {
	senderWindow(event);
	if (daemon.isRemote()) return { ok: false, message: REMOTE_ONLY_HERE };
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

/** The chat's worktree folder, from the daemon. */
async function sessionWorktree(sessionId: string): Promise<string> {
	const res = await daemon.request({ method: "GET", path: `/api/v1/sessions/${encodeURIComponent(sessionId)}` });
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
	if (daemon.isRemote()) return { ok: false, message: REMOTE_ONLY_HERE };
	const checked = validateOpenInRequest(raw);
	if (!checked.ok) return { ok: false, message: checked.reason };
	try {
		const dir = await sessionWorktree(checked.sessionId);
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
 * running unpackaged on macOS. A development run reads `assets/` beside the
 * build output (`.vite/build`); a packaged app reads the copy Forge put in
 * Resources.
 */
function windowIconPath(): string | undefined {
	const file = process.platform === "win32" ? "icon.ico" : "icon.png";
	const candidate = app.isPackaged
		? path.join(process.resourcesPath, file)
		: path.join(__dirname, "../../assets", file);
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
	win.on("closed", () => appWindows.delete(win));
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

app.on("second-instance", () => {
	if (mainWindow) bringForward(mainWindow);
	else createMainWindow();
});

app.whenReady().then(() => {
	// A packaged macOS app takes its Dock icon from the bundle.
	if (process.platform === "darwin" && !app.isPackaged) {
		const iconPath = windowIconPath();
		if (iconPath) app.dock?.setIcon(nativeImage.createFromPath(iconPath));
	}
	void applyConnection();
	createMainWindow();
	updater.start();
	app.on("activate", () => {
		if (BrowserWindow.getAllWindows().length === 0) createMainWindow();
	});
});

// Chat windows keep the app running after the main window closes; the app
// quits once the last window is gone (except on macOS).
app.on("window-all-closed", () => {
	if (process.platform !== "darwin") app.quit();
});

// Stop the daemon before quitting. If this is skipped (a crash), the daemon
// still stops: its stdin pipe closes when this process exits.
let quitting = false;
app.on("before-quit", (event) => {
	if (quitting) return;
	quitting = true;
	event.preventDefault();
	updater.stop();
	events.stop();
	void daemon.stop().finally(() => app.quit());
});
