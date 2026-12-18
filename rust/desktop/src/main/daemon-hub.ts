// The daemon the app uses right now: its own (`DaemonSupervisor`) or a
// server's (`RemoteDaemon`), behind one surface. Switching stops the old one
// (the local daemon, with its chats) before the new one starts, and state
// reports from a replaced backend are dropped.

import type { DaemonRequest, DaemonResponse, DaemonState } from "../shared/bridge";

export interface DaemonBackend {
	getState(): DaemonState;
	connection(): { baseUrl: string; token: string } | null;
	start(): void;
	stop(): Promise<void>;
	restart(): Promise<void>;
	request(req: DaemonRequest): Promise<DaemonResponse>;
}

/** Makes a backend that reports its state through `onState`. */
export type BackendFactory = (onState: (state: DaemonState) => void) => DaemonBackend;

export interface Ready {
	baseUrl: string;
	token: string;
	/** Which daemon: `local`, or the server's URL. */
	source: string;
}

/** A backend that never starts, for a connection that cannot be made (an unreadable saved token). */
export class FailedBackend implements DaemonBackend {
	constructor(private readonly state: DaemonState) {}
	getState(): DaemonState {
		return this.state;
	}
	connection(): null {
		return null;
	}
	start(): void {}
	async stop(): Promise<void> {}
	async restart(): Promise<void> {}
	async request(): Promise<DaemonResponse> {
		return { status: 503, ok: false, body: { error: "unavailable", code: "DAEMON_NOT_READY", message: this.state.phase === "failed" ? this.state.message : "No daemon." } };
	}
}

export class DaemonHub {
	private backend: DaemonBackend;
	private source = "local";
	private switching: Promise<void> = Promise.resolve();

	constructor(private readonly onChange: (state: DaemonState, ready: Ready | null) => void) {
		this.backend = new FailedBackend({ phase: "starting" });
	}

	getState(): DaemonState {
		return this.backend.getState();
	}

	connection(): Ready | null {
		const c = this.backend.connection();
		return c ? { ...c, source: this.source } : null;
	}

	/** Whether the app uses a server rather than its own daemon. */
	isRemote(): boolean {
		return this.source !== "local";
	}

	/**
	 * Switches to the backend `make` builds (`source`: `local` or the server's
	 * URL). Calls run one after another, so overlapping switches end on the last.
	 */
	use(make: BackendFactory, source: string): Promise<void> {
		this.switching = this.switching.then(async () => {
			const old = this.backend;
			let next: DaemonBackend | null = null;
			next = make((state) => {
				if (this.backend === next) this.onChange(state, this.connection());
			});
			await old.stop();
			this.backend = next;
			this.source = source;
			this.onChange(next.getState(), this.connection());
			next.start();
		});
		return this.switching;
	}

	restart(): Promise<void> {
		return this.backend.restart();
	}

	stop(): Promise<void> {
		return this.backend.stop();
	}

	request(req: DaemonRequest): Promise<DaemonResponse> {
		return this.backend.request(req);
	}
}
