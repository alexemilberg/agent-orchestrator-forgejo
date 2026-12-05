import { contextBridge, ipcRenderer, type IpcRendererEvent } from "electron";
import { IPC, type AorsBridge, type DaemonRequest, type DaemonState } from "./shared/bridge";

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
};

contextBridge.exposeInMainWorld("aors", bridge);
