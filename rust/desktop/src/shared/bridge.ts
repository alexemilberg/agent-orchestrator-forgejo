// The contract between the main process and the renderer.
//
// The renderer never talks to the daemon directly: it has no token and its
// requests would carry an Origin, which the daemon refuses. It asks the main
// process through `window.aors`, and the main process calls the daemon.

export type DaemonState =
	| { phase: "starting" }
	| { phase: "ready"; pid: number; port: number; version: string; home: string }
	| { phase: "failed"; message: string; detail?: string };

export type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export interface DaemonRequest {
	method: HttpMethod;
	/** Must start with `/api/v1/`. */
	path: string;
	body?: unknown;
}

export interface DaemonResponse<T = unknown> {
	status: number;
	ok: boolean;
	/** Parsed JSON body; `null` when the response had none. */
	body: T | null;
}

/** Error body in the Go daemon's envelope shape. */
export interface ApiErrorBody {
	error: string;
	code: string;
	message: string;
	requestId?: string;
}

export interface AorsBridge {
	getDaemonState(): Promise<DaemonState>;
	/** Returns an unsubscribe function. */
	onDaemonState(listener: (state: DaemonState) => void): () => void;
	restartDaemon(): Promise<void>;
	request<T = unknown>(req: DaemonRequest): Promise<DaemonResponse<T>>;
}

export const IPC = {
	getState: "aors:daemon:get-state",
	stateChanged: "aors:daemon:state-changed",
	restart: "aors:daemon:restart",
	request: "aors:daemon:request",
} as const;
