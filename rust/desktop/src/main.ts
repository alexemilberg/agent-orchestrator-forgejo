import { app, BrowserWindow, clipboard, dialog, ipcMain, shell, type IpcMainInvokeEvent } from "electron";
import { existsSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { IPC, type ChangeEvent, type DaemonState } from "./shared/bridge";
import { browserWindowChrome, isWindowControl, validateWindowBounds, WINDOW_DEFAULT, WINDOW_MIN, type DesktopWindowState } from "./shared/window-chrome";
import { DaemonSupervisor } from "./main/daemon";
import { EventStream } from "./main/event-stream";
import { resolveDaemonBinary, resolveDaemonHome, resolveUserDataDir, validateClipboardText, validateDaemonRequest, validateOpenPath } from "./main/daemon-protocol";

declare const MAIN_WINDOW_VITE_DEV_SERVER_URL: string | undefined;
declare const MAIN_WINDOW_VITE_NAME: string;

// Pin all Electron-owned state (Chromium cache, cookies, storage, crash dumps)
// under ~/.ao, never the OS default app-data folder (see CLAUDE.md). Must run
// before the app is ready. Development gets its own profile so it can run
// beside a packaged build.
app.setName("orc");
app.setPath("userData", resolveUserDataDir(process.env, os.homedir(), app.isPackaged));

if (!app.requestSingleInstanceLock()) {
	app.quit();
}

let mainWindow: BrowserWindow | null = null;

// Live changes from the daemon, forwarded to the window.
const events = new EventStream({
	onEvent: (event: ChangeEvent) => {
		mainWindow?.webContents.send(IPC.event, event);
	},
});

const daemon = new DaemonSupervisor({
	home: resolveDaemonHome(process.env, os.homedir(), app.isPackaged),
	resolveBinary: () =>
		resolveDaemonBinary({
			env: process.env,
			platform: process.platform,
			isPackaged: app.isPackaged,
			appPath: app.getAppPath(),
			resourcesPath: process.resourcesPath,
			exists: existsSync,
		}),
	onState: (state: DaemonState) => {
		mainWindow?.webContents.send(IPC.stateChanged, state);
		const connection = daemon.connection();
		if (connection) events.start(connection.port, connection.token);
		else events.stop();
	},
});

/** Only our own window may call the IPC handlers. */
function fromMainWindow(event: IpcMainInvokeEvent): boolean {
	return mainWindow !== null && event.sender === mainWindow.webContents;
}

ipcMain.handle(IPC.getState, (event) => {
	if (!fromMainWindow(event)) throw new Error("forbidden");
	return daemon.getState();
});

ipcMain.handle(IPC.restart, async (event) => {
	if (!fromMainWindow(event)) throw new Error("forbidden");
	await daemon.restart();
});

ipcMain.handle(IPC.request, (event, raw: unknown) => {
	if (!fromMainWindow(event)) throw new Error("forbidden");
	const checked = validateDaemonRequest(raw);
	if (!checked.ok) {
		return { status: 400, ok: false, body: { error: "bad_request", code: "INVALID_BRIDGE_REQUEST", message: checked.reason } };
	}
	return daemon.request(checked.req);
});

ipcMain.handle(IPC.pickFolder, async (event) => {
	if (!fromMainWindow(event) || !mainWindow) throw new Error("forbidden");
	const result = await dialog.showOpenDialog(mainWindow, { title: "Add project", properties: ["openDirectory"] });
	return result.canceled ? null : (result.filePaths[0] ?? null);
});

ipcMain.handle(IPC.openPath, async (event, raw: unknown) => {
	if (!fromMainWindow(event)) throw new Error("forbidden");
	const checked = validateOpenPath(raw);
	if (!checked.ok) return { ok: false, message: checked.reason };
	const error = await shell.openPath(checked.path);
	return error ? { ok: false, message: error } : { ok: true };
});

// The native clipboard, not `navigator.clipboard`: that needs the document
// focused and a permission the renderer cannot prompt for.
ipcMain.handle(IPC.copyText, (event, raw: unknown) => {
	if (!fromMainWindow(event)) throw new Error("forbidden");
	const checked = validateClipboardText(raw);
	if (!checked.ok) return false;
	clipboard.writeText(checked.text);
	return true;
});

ipcMain.handle(IPC.windowGetState, (event) => {
	if (!fromMainWindow(event)) throw new Error("forbidden");
	return currentWindowState();
});

ipcMain.handle(IPC.windowControl, (event, raw: unknown) => {
	if (!fromMainWindow(event) || !mainWindow) throw new Error("forbidden");
	if (!isWindowControl(raw)) return false;
	if (raw === "minimize") mainWindow.minimize();
	else if (raw === "toggle-maximize") {
		if (mainWindow.isMaximized()) mainWindow.unmaximize();
		else mainWindow.maximize();
	} else mainWindow.close();
	return true;
});

ipcMain.handle(IPC.windowGetBounds, (event) => {
	if (!fromMainWindow(event) || !mainWindow) throw new Error("forbidden");
	const bounds = mainWindow.getBounds();
	return { x: bounds.x, y: bounds.y, width: bounds.width, height: bounds.height };
});

ipcMain.handle(IPC.windowSetBounds, (event, raw: unknown) => {
	if (!fromMainWindow(event) || !mainWindow) throw new Error("forbidden");
	if (mainWindow.isMaximized() || mainWindow.isFullScreen()) return false;
	const bounds = validateWindowBounds(raw);
	if (!bounds) return false;
	mainWindow.setBounds(bounds);
	return true;
});

function devServerUrl(): string | undefined {
	return typeof MAIN_WINDOW_VITE_DEV_SERVER_URL !== "undefined" && MAIN_WINDOW_VITE_DEV_SERVER_URL
		? MAIN_WINDOW_VITE_DEV_SERVER_URL
		: undefined;
}

function currentWindowState(): DesktopWindowState {
	const win = mainWindow;
	if (!win) return { maximized: false, fullScreen: false };
	return { maximized: win.isMaximized(), fullScreen: win.isFullScreen() };
}

function publishWindowState(): void {
	const win = mainWindow;
	if (!win || win.isDestroyed()) return;
	win.webContents.send(IPC.windowState, currentWindowState());
}

function createWindow(): void {
	mainWindow = new BrowserWindow({
		width: WINDOW_DEFAULT.width,
		height: WINDOW_DEFAULT.height,
		minWidth: WINDOW_MIN.width,
		minHeight: WINDOW_MIN.height,
		title: "orc",
		backgroundColor: "#1c1c1b",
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

	mainWindow.once("ready-to-show", () => mainWindow?.show());
	mainWindow.on("maximize", publishWindowState);
	mainWindow.on("unmaximize", publishWindowState);
	mainWindow.on("enter-full-screen", publishWindowState);
	mainWindow.on("leave-full-screen", publishWindowState);
	if (process.platform !== "darwin") mainWindow.setMenuBarVisibility(false);
	mainWindow.on("closed", () => {
		mainWindow = null;
	});

	// The window shows only the app. Links to the web open in the browser.
	mainWindow.webContents.setWindowOpenHandler(({ url }) => {
		if (url.startsWith("https://")) void shell.openExternal(url);
		return { action: "deny" };
	});
	mainWindow.webContents.on("will-navigate", (event, url) => {
		const dev = devServerUrl();
		if (dev && url.startsWith(dev)) return;
		event.preventDefault();
	});

	const dev = devServerUrl();
	if (dev) {
		void mainWindow.loadURL(dev);
	} else {
		void mainWindow.loadFile(path.join(__dirname, `../renderer/${MAIN_WINDOW_VITE_NAME}/index.html`));
	}
}

app.on("second-instance", () => {
	if (!mainWindow) return;
	if (mainWindow.isMinimized()) mainWindow.restore();
	mainWindow.focus();
});

app.whenReady().then(() => {
	daemon.start();
	createWindow();
	app.on("activate", () => {
		if (BrowserWindow.getAllWindows().length === 0) createWindow();
	});
});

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
	events.stop();
	void daemon.stop().finally(() => app.quit());
});
