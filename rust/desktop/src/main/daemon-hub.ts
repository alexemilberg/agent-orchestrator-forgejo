// The daemons the app is connected to: its own (`DaemonSupervisor`) and any
// number of servers (`RemoteDaemon`), side by side, each behind one surface
// and named by its daemon id (`local`, `env` or a saved server's id).
//
// `sync` brings the set in line with the settings: daemons no longer wanted
// stop, new ones start, and one whose connection changed (another address
// or token) is replaced. Daemons that did not change keep running, with
// their chats. State reports from a stopped or replaced backend are dropped.

import type { DaemonInfo, DaemonRequest, DaemonResponse, DaemonState } from "../shared/bridge";
import { LOCAL_DAEMON } from "../shared/daemon-ids";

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

/** One daemon the app should be connected to. */
export interface DaemonSpec {
	id: string;
	/** How the app names it: "This computer", or the server's address. */
	label: string;
	/** Changes when the connection does (address, token); a new key replaces the backend. */
	key: string;
	make: BackendFactory;
}

export interface Ready {
	baseUrl: string;
	token: string;
}

export interface HubListener {
	/** A daemon's state changed; `ready` is set while it can be reached. */
	onState(id: string, state: DaemonState, ready: Ready | null): void;
	/** A daemon was stopped and dropped. */
	onRemoved(id: string): void;
	/** The daemons, or one's state, changed. */
	onList(daemons: DaemonInfo[]): void;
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
		return notReady(this.state.phase === "failed" ? this.state.message : "No daemon.");
	}
}

function notReady(message: string): DaemonResponse {
	return { status: 503, ok: false, body: { error: "unavailable", code: "DAEMON_NOT_READY", message } };
}

interface Entry {
	id: string;
	label: string;
	key: string;
	backend: DaemonBackend;
}

export class DaemonHub {
	private entries: Entry[] = [];
	private syncing: Promise<void> = Promise.resolve();

	constructor(private readonly listener: HubListener) {}

	/** Every daemon, in the settings' order (this computer's first). */
	list(): DaemonInfo[] {
		return this.entries.map((e) => ({ id: e.id, label: e.label, state: e.backend.getState() }));
	}

	has(id: string): boolean {
		return this.entries.some((e) => e.id === id);
	}

	connection(id: string): Ready | null {
		return this.entry(id)?.backend.connection() ?? null;
	}

	/** Whether `id` is a server rather than this computer's daemon. */
	isRemote(id: string): boolean {
		return id !== LOCAL_DAEMON;
	}

	/**
	 * Makes the running daemons match `specs`. Calls run one after another, so
	 * overlapping syncs end on the last.
	 */
	sync(specs: DaemonSpec[]): Promise<void> {
		this.syncing = this.syncing.then(async () => {
			const wanted = new Map(specs.map((s) => [s.id, s]));
			const keep = this.entries.filter((e) => wanted.get(e.id)?.key === e.key);
			const drop = this.entries.filter((e) => !keep.includes(e));
			// Out of the list first, so their last reports are dropped.
			this.entries = keep;
			await Promise.all(drop.map((e) => e.backend.stop()));
			for (const e of drop) if (!wanted.has(e.id)) this.listener.onRemoved(e.id);

			const started: Entry[] = [];
			this.entries = specs.map((spec) => {
				const kept = keep.find((e) => e.id === spec.id);
				if (kept) return { ...kept, label: spec.label };
				const entry: Entry = { id: spec.id, label: spec.label, key: spec.key, backend: undefined as unknown as DaemonBackend };
				entry.backend = spec.make((state) => {
					if (this.entries.some((e) => e.backend === entry.backend)) this.report(entry, state);
				});
				started.push(entry);
				return entry;
			});
			for (const entry of started) this.listener.onState(entry.id, entry.backend.getState(), entry.backend.connection());
			this.listener.onList(this.list());
			for (const entry of started) entry.backend.start();
		});
		return this.syncing;
	}

	/** Waits for the sync under way, if any. */
	settled(): Promise<void> {
		return this.syncing;
	}

	restart(id: string): Promise<void> {
		return this.entry(id)?.backend.restart() ?? Promise.resolve();
	}

	/** Stops every daemon (quitting, installing an update). */
	async stopAll(): Promise<void> {
		await this.syncing;
		await Promise.all(this.entries.map((e) => e.backend.stop()));
	}

	request(id: string, req: DaemonRequest): Promise<DaemonResponse> {
		const entry = this.entry(id);
		return entry ? entry.backend.request(req) : Promise.resolve(notReady("That daemon is not connected to this app any more."));
	}

	private entry(id: string): Entry | undefined {
		return this.entries.find((e) => e.id === id);
	}

	private report(entry: Entry, state: DaemonState): void {
		this.listener.onState(entry.id, state, entry.backend.connection());
		this.listener.onList(this.list());
	}
}
