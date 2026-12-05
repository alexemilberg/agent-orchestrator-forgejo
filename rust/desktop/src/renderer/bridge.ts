import type { AorsBridge, DaemonResponse, DaemonState } from "../shared/bridge";

/**
 * The main-process bridge. In development the renderer can also be opened in
 * a plain browser (Vite's dev server) to look at the UI; it then uses a fake
 * bridge whose state comes from `?daemon=starting|ready|failed`.
 */
export function getBridge(): AorsBridge {
	if (window.aors) return window.aors;
	if (import.meta.env.DEV) return previewBridge();
	throw new Error("The desktop bridge is missing.");
}

function previewBridge(): AorsBridge {
	const which = new URLSearchParams(window.location.search).get("daemon") ?? "ready";
	const state: DaemonState =
		which === "starting"
			? { phase: "starting" }
			: which === "failed"
				? {
						phase: "failed",
						message: "The daemon exited before it was ready (code 1).",
						detail: "aors: aors is already running for /home/me/.ao/rust/dev (pid 4242, port 3301)",
					}
				: { phase: "ready", pid: 4242, port: 51234, version: "0.1.0", home: "/home/me/.ao/rust/dev" };
	return {
		getDaemonState: async () => state,
		onDaemonState: () => () => {},
		restartDaemon: async () => {},
		request: async <T,>(): Promise<DaemonResponse<T>> => ({
			status: 200,
			ok: true,
			body: {
				service: "aors",
				version: "0.1.0",
				pid: 4242,
				startedAt: new Date().toISOString(),
				home: "/home/me/.ao/rust/dev",
				dataDir: "/home/me/.ao/rust/dev/data",
			} as T,
		}),
	};
}
