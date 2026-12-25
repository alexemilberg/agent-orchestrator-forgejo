import { contextBridge, ipcRenderer, type IpcRendererEvent } from "electron";
import { IPC, type OrcBridge, type ChangeEvent, type CloneEvent, type CloneInput, type ConnectionChange, type ConnectionResult, type ConnectionsView, type DaemonInfo, type DaemonRequest, type UpdateState } from "./shared/bridge";
import type { ChatWindowTarget } from "./shared/chat-window";
import type { ChatToOpen, NotificationSettings } from "./shared/notifications";
import type { OpenInResult, OpenTargets } from "./shared/open-in";
import type { WindowTheme } from "./shared/window-theme";
import type { CloseAction, CloseSettings } from "./shared/window-close";
import type { CursorPoint, DesktopWindowState, WindowBounds, WindowControl } from "./shared/window-chrome";

const bridge: OrcBridge = {
	getDaemons: () => ipcRenderer.invoke(IPC.daemonsGet) as Promise<DaemonInfo[]>,
	onDaemons: (listener) => {
		const handler = (_event: IpcRendererEvent, daemons: DaemonInfo[]) => listener(daemons);
		ipcRenderer.on(IPC.daemonsChanged, handler);
		return () => {
			ipcRenderer.removeListener(IPC.daemonsChanged, handler);
		};
	},
	restartDaemon: (daemonId: string) => ipcRenderer.invoke(IPC.restart, daemonId),
	getConnections: () => ipcRenderer.invoke(IPC.connectionsGet) as Promise<ConnectionsView>,
	updateConnections: (change: ConnectionChange) => ipcRenderer.invoke(IPC.connectionsUpdate, change) as Promise<ConnectionResult>,
	request: (daemonId: string, req: DaemonRequest) => ipcRenderer.invoke(IPC.request, daemonId, req),
	onDaemonEvent: (listener) => {
		const handler = (_event: IpcRendererEvent, change: ChangeEvent) => listener(change);
		ipcRenderer.on(IPC.event, handler);
		return () => {
			ipcRenderer.removeListener(IPC.event, handler);
		};
	},
	startClone: (daemonId: string, input: CloneInput) => ipcRenderer.invoke(IPC.cloneStart, daemonId, input) as Promise<string>,
	cancelClone: (cloneId: string) => ipcRenderer.invoke(IPC.cloneCancel, cloneId) as Promise<void>,
	onCloneEvent: (listener) => {
		const handler = (_event: IpcRendererEvent, cloneId: string, frame: CloneEvent) => listener(cloneId, frame);
		ipcRenderer.on(IPC.cloneEvent, handler);
		return () => {
			ipcRenderer.removeListener(IPC.cloneEvent, handler);
		};
	},
	pickFolder: () => ipcRenderer.invoke(IPC.pickFolder),
	openPath: (daemonId: string, folder: string) => ipcRenderer.invoke(IPC.openPath, daemonId, folder),
	copyText: (text: string) => ipcRenderer.invoke(IPC.copyText, text),
	getOpenTargets: () => ipcRenderer.invoke(IPC.openTargets) as Promise<OpenTargets>,
	openSessionIn: (sessionId: string, targetId?: string) => ipcRenderer.invoke(IPC.openSessionIn, { sessionId, targetId }) as Promise<OpenInResult>,
	setOpenInDefault: (targetId: string) => ipcRenderer.invoke(IPC.openInDefault, targetId) as Promise<{ ok: true } | { ok: false; message: string }>,
	setOpenInTerminal: (terminalId: string) => ipcRenderer.invoke(IPC.openInTerminal, terminalId) as Promise<{ ok: true } | { ok: false; message: string }>,
	platform: process.platform,
	getSystemLocale: () => ipcRenderer.invoke(IPC.systemLocale) as Promise<string>,
	getWindowState: () => ipcRenderer.invoke(IPC.windowGetState) as Promise<DesktopWindowState>,
	onWindowState: (listener) => {
		const handler = (_event: IpcRendererEvent, state: DesktopWindowState) => listener(state);
		ipcRenderer.on(IPC.windowState, handler);
		return () => {
			ipcRenderer.removeListener(IPC.windowState, handler);
		};
	},
	windowControl: (action: WindowControl) => ipcRenderer.invoke(IPC.windowControl, action) as Promise<boolean>,
	getWindowBounds: () => ipcRenderer.invoke(IPC.windowGetBounds) as Promise<WindowBounds>,
	setWindowBounds: (bounds: WindowBounds) => ipcRenderer.invoke(IPC.windowSetBounds, bounds) as Promise<boolean>,
	getCursorPoint: () => ipcRenderer.invoke(IPC.windowCursorPoint) as Promise<CursorPoint | null>,
	openChatWindow: (target: ChatWindowTarget) => ipcRenderer.invoke(IPC.windowOpenChat, target) as Promise<boolean>,
	getChatWindows: () => ipcRenderer.invoke(IPC.windowGetChatWindows) as Promise<string[]>,
	onChatWindows: (listener) => {
		const handler = (_event: IpcRendererEvent, sessionIds: string[]) => listener(sessionIds);
		ipcRenderer.on(IPC.windowChatWindows, handler);
		return () => {
			ipcRenderer.removeListener(IPC.windowChatWindows, handler);
		};
	},
	getNotificationSettings: () => ipcRenderer.invoke(IPC.notificationsGet) as Promise<NotificationSettings>,
	updateNotificationSettings: (change: Partial<NotificationSettings>) => ipcRenderer.invoke(IPC.notificationsUpdate, change) as Promise<NotificationSettings>,
	setShownChat: (sessionId: string | null) => ipcRenderer.invoke(IPC.shownChat, sessionId) as Promise<void>,
	takeChatToOpen: () => ipcRenderer.invoke(IPC.takeChatToOpen) as Promise<ChatToOpen | null>,
	onChatToOpen: (listener) => {
		const handler = () => listener();
		ipcRenderer.on(IPC.chatToOpen, handler);
		return () => {
			ipcRenderer.removeListener(IPC.chatToOpen, handler);
		};
	},
	getUpdateState: () => ipcRenderer.invoke(IPC.updateGetState) as Promise<UpdateState>,
	onUpdateState: (listener) => {
		const handler = (_event: IpcRendererEvent, state: UpdateState) => listener(state);
		ipcRenderer.on(IPC.updateState, handler);
		return () => {
			ipcRenderer.removeListener(IPC.updateState, handler);
		};
	},
	checkForUpdates: () => ipcRenderer.invoke(IPC.updateCheck) as Promise<void>,
	installUpdate: () => ipcRenderer.invoke(IPC.updateInstall) as Promise<boolean>,
	setWindowTheme: (theme: WindowTheme) => ipcRenderer.invoke(IPC.themeSet, theme) as Promise<void>,
	getCloseSettings: () => ipcRenderer.invoke(IPC.closeGet) as Promise<CloseSettings>,
	setCloseAction: (action: CloseAction) => ipcRenderer.invoke(IPC.closeSet, action) as Promise<boolean>,
	onNewChat: (listener) => {
		const handler = () => listener();
		ipcRenderer.on(IPC.newChat, handler);
		return () => {
			ipcRenderer.removeListener(IPC.newChat, handler);
		};
	},
	takeNewChat: () => ipcRenderer.invoke(IPC.newChatTake) as Promise<boolean>,
};

contextBridge.exposeInMainWorld("orc", bridge);
