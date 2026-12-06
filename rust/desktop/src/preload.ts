import { contextBridge, ipcRenderer, type IpcRendererEvent } from "electron";
import { IPC, type AorsBridge, type ChangeEvent, type DaemonRequest, type DaemonState } from "./shared/bridge";

const bridge: AorsBridge = {
	getDaemonState: () => ipcRenderer.invoke(IPC.getState),
	onDaemonState: (listener) => {
		const handler = (_event: IpcRendererEvent, state: DaemonState) => listener(state);
		ipcRenderer.on(IPC.stateChanged, handler);
		return () => {
			ipcRenderer.removeListener(IPC.stateChanged, handler);
		};
	},
	restartDaemon: () => ipcRenderer.invoke(IPC.restart),
	request: (req: DaemonRequest) => ipcRenderer.invoke(IPC.request, req),
	onDaemonEvent: (listener) => {
		const handler = (_event: IpcRendererEvent, change: ChangeEvent) => listener(change);
		ipcRenderer.on(IPC.event, handler);
		return () => {
			ipcRenderer.removeListener(IPC.event, handler);
		};
	},
	pickFolder: () => ipcRenderer.invoke(IPC.pickFolder),
	openPath: (folder: string) => ipcRenderer.invoke(IPC.openPath, folder),
	copyText: (text: string) => ipcRenderer.invoke(IPC.copyText, text),
};

contextBridge.exposeInMainWorld("aors", bridge);
