// A daemon on another machine: `orcd serve` reached over the network with a
// device token (`orcd token create`), instead of one this app starts.
//
// - The token stays in the main process, as the local daemon's does; the
//   renderer still goes through `window.orc`.
// - While connected, `/healthz` is polled; a server that stops answering (or
//   restarts) moves the state on, and the app reconnects by itself.
// - A refused token is not retried: only a new token can fix it.

import type { DaemonRequest, DaemonResponse, DaemonState } from "../shared/bridge";
import { reconnectDelay } from "./daemon-protocol";

const REQUEST_TIMEOUT_MS = 30_000;
const PROBE_TIMEOUT_MS = 8_000;
const HEALTH_EVERY_MS = 10_000;
/** Longest wait between reconnect attempts. */
const MAX_RETRY_MS = 15_000;

/**
 * A server address the user typed: `http(s)://host[:port][/prefix]`, with a
 * bare host taken as `http://`. No credentials, query or fragment; the
 * trailing slash is dropped. A path prefix is kept, for a reverse proxy
 * that serves orcd under one.
 */
export function normalizeServerUrl(raw: string): { ok: true; url: string } | { ok: false; reason: string } {
	let value = raw.trim();
	if (!value) return { ok: false, reason: "Enter the server's address." };
	if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(value)) value = `http://${value}`;
	let url: URL;
	try {
		url = new URL(value);
	} catch {
		return { ok: false, reason: "That is not a valid address." };
	}
	if (url.protocol !== "http:" && url.protocol !== "https:") return { ok: false, reason: "The address must start with http:// or https://." };
	if (url.username || url.password) return { ok: false, reason: "Leave credentials out of the address; the token goes in its own field." };
	if (url.search || url.hash) return { ok: false, reason: "The address cannot have a query or fragment." };
	if (!url.hostname) return { ok: false, reason: "The address needs a host." };
	const path = url.pathname.replace(/\/+$/, "");
	return { ok: true, url: `${url.protocol}//${url.host}${path}` };
}

/** The port a server URL reaches, for the daemon state's `port`. */
export function urlPort(url: string): number {
	const u = new URL(url);
	if (u.port) return Number(u.port);
	return u.protocol === "https:" ? 443 : 80;
}

/** `host:port[/prefix]`, for showing where the app is connected. */
export function urlAddress(url: string): string {
	const u = new URL(url);
	return `${u.hostname}:${urlPort(url)}${u.pathname === "/" ? "" : u.pathname}`;
}

/**
 * Whether this app and a daemon of `daemon`'s version are meant to work
 * together: the same major and minor version (orc releases both together,
 * and the API may change in a minor release). Unreadable versions pass.
 */
export function versionsMatch(app: string, daemon: string): boolean {
	const parse = (v: string) => /^v?(\d+)\.(\d+)/.exec(v.trim());
	const a = parse(app);
	const d = parse(daemon);
	if (!a || !d) return true;
	return a[1] === d[1] && a[2] === d[2];
}

/** How long a file's upload may take. */
const UPLOAD_TIMEOUT_MS = 10 * 60_000;

/** Sends one API request to the daemon at `baseUrl` with its token. */
export async function sendDaemonRequest(
	baseUrl: string,
	token: string,
	req: DaemonRequest,
	fetchImpl: typeof fetch = fetch,
	timeoutMs = REQUEST_TIMEOUT_MS,
): Promise<DaemonResponse> {
	const headers: Record<string, string> = { Authorization: `Bearer ${token}`, Accept: "application/json" };
	let body: string | Uint8Array<ArrayBuffer> | undefined;
	if (req.body instanceof Uint8Array) {
		// A file to upload, as it is; a slow link gets time for it.
		headers["Content-Type"] = "application/octet-stream";
		body = req.body as Uint8Array<ArrayBuffer>;
		timeoutMs = Math.max(timeoutMs, UPLOAD_TIMEOUT_MS);
	} else if (req.body !== undefined) {
		headers["Content-Type"] = "application/json";
		body = JSON.stringify(req.body);
	}
	try {
		const res = await fetchImpl(`${baseUrl}${req.path}`, {
			method: req.method,
			headers,
			body,
			signal: AbortSignal.timeout(timeoutMs),
		});
		const text = await res.text();
		let parsed: unknown = null;
		if (text) {
			try {
				parsed = JSON.parse(text);
			} catch {
				parsed = { error: "bad_response", code: "INVALID_JSON", message: "The daemon sent a response that is not JSON." };
			}
		}
		return { status: res.status, ok: res.ok, body: parsed };
	} catch (err) {
		return {
			status: 502,
			ok: false,
			body: { error: "unavailable", code: "DAEMON_UNREACHABLE", message: err instanceof Error ? err.message : String(err) },
		};
	}
}

/** `GET /api/v1/daemon`, the fields a connection uses. */
export interface ServerInfo {
	version: string;
	pid: number;
	home: string;
}

export type ProbeResult =
	| { ok: true; info: ServerInfo }
	| { ok: false; reason: "unreachable" | "unauthorized" | "not_orc"; message: string; detail?: string };

/** Checks that `url` is an orc daemon and that it takes `token`. */
export async function probeServer(url: string, token: string, fetchImpl: typeof fetch = fetch): Promise<ProbeResult> {
	let health: Response;
	try {
		health = await fetchImpl(`${url}/healthz`, { signal: AbortSignal.timeout(PROBE_TIMEOUT_MS) });
	} catch (err) {
		return { ok: false, reason: "unreachable", message: `The server at ${url} does not answer.`, detail: err instanceof Error ? err.message : String(err) };
	}
	const probe = (await health.json().catch(() => null)) as { service?: unknown } | null;
	if (!health.ok || probe?.service !== "orcd") {
		return { ok: false, reason: "not_orc", message: `${url} answers, but it is not an orc daemon.`, detail: `GET /healthz answered ${health.status}.` };
	}
	const res = await sendDaemonRequest(url, token, { method: "GET", path: "/api/v1/daemon" }, fetchImpl, PROBE_TIMEOUT_MS);
	if (res.status === 401) {
		return { ok: false, reason: "unauthorized", message: "The server refused this computer's token.", detail: "Make a new one on the server with `orcd token create <name>`." };
	}
	const body = res.body as Partial<ServerInfo> & { message?: string } | null;
	if (!res.ok || typeof body?.version !== "string") {
		if (res.status === 502) return { ok: false, reason: "unreachable", message: `The server at ${url} does not answer.`, detail: body?.message };
		return { ok: false, reason: "not_orc", message: `The server answered ${res.status}.`, detail: body?.message };
	}
	return { ok: true, info: { version: body.version, pid: Number(body.pid ?? 0), home: String(body.home ?? "") } };
}

export interface RemoteDaemonOptions {
	url: string;
	token: string;
	/** This app's version, to compare with the server's. */
	appVersion: string;
	onState: (state: DaemonState) => void;
	fetchImpl?: typeof fetch;
}

/** The daemon at `url`: same surface as the local `DaemonSupervisor`. */
export class RemoteDaemon {
	private state: DaemonState;
	private timer: ReturnType<typeof setTimeout> | null = null;
	private attempt = 0;
	/** Bumped by start and stop, so a probe from before is ignored. */
	private generation = 0;
	private readonly fetchImpl: typeof fetch;

	constructor(private readonly opts: RemoteDaemonOptions) {
		this.fetchImpl = opts.fetchImpl ?? fetch;
		this.state = { phase: "starting", remote: { url: opts.url } };
	}

	getState(): DaemonState {
		return this.state;
	}

	/** Base URL and token of the connected server, for main-process clients only. */
	connection(): { baseUrl: string; token: string } | null {
		return this.state.phase === "ready" ? { baseUrl: this.opts.url, token: this.opts.token } : null;
	}

	start(): void {
		this.clearTimer();
		const generation = ++this.generation;
		this.attempt = 0;
		this.setState({ phase: "starting", remote: { url: this.opts.url } });
		void this.connect(generation);
	}

	async stop(): Promise<void> {
		this.generation++;
		this.clearTimer();
	}

	async restart(): Promise<void> {
		await this.stop();
		this.start();
	}

	async request(req: DaemonRequest): Promise<DaemonResponse> {
		const connection = this.connection();
		if (!connection) {
			return { status: 503, ok: false, body: { error: "unavailable", code: "DAEMON_NOT_READY", message: "The server is not connected." } };
		}
		const res = await sendDaemonRequest(connection.baseUrl, connection.token, req, this.fetchImpl);
		// A request that cannot reach the server: check now rather than at the next poll.
		if (res.status === 502) this.scheduleHealth(this.generation, 0);
		return res;
	}

	private setState(state: DaemonState): void {
		this.state = state;
		this.opts.onState(state);
	}

	private clearTimer(): void {
		if (this.timer) clearTimeout(this.timer);
		this.timer = null;
	}

	private async connect(generation: number): Promise<void> {
		const result = await probeServer(this.opts.url, this.opts.token, this.fetchImpl);
		if (generation !== this.generation) return;
		const remote = { url: this.opts.url };
		if (!result.ok) {
			this.setState({ phase: "failed", message: result.message, detail: result.detail, remote, reason: result.reason === "unauthorized" ? "unauthorized" : "unreachable" });
			// Only a new token fixes a refused one.
			if (result.reason !== "unauthorized") {
				const delay = Math.min(reconnectDelay(this.attempt++) * 2, MAX_RETRY_MS);
				this.timer = setTimeout(() => void this.connect(generation), delay);
			}
			return;
		}
		this.attempt = 0;
		const { info } = result;
		this.setState({
			phase: "ready",
			pid: info.pid,
			port: urlPort(this.opts.url),
			version: info.version,
			home: info.home,
			address: urlAddress(this.opts.url),
			remote,
			...(versionsMatch(this.opts.appVersion, info.version) ? {} : { versionMismatch: { app: this.opts.appVersion, daemon: info.version } }),
		});
		this.scheduleHealth(generation, HEALTH_EVERY_MS);
	}

	/** Polls `/healthz`; a silent or restarted server reconnects. */
	private scheduleHealth(generation: number, delay: number): void {
		this.clearTimer();
		this.timer = setTimeout(async () => {
			if (generation !== this.generation) return;
			const pid = this.state.phase === "ready" ? this.state.pid : null;
			let alive: { pid?: unknown } | null = null;
			try {
				const res = await this.fetchImpl(`${this.opts.url}/healthz`, { signal: AbortSignal.timeout(PROBE_TIMEOUT_MS) });
				alive = res.ok ? ((await res.json()) as { pid?: unknown }) : null;
			} catch {
				alive = null;
			}
			if (generation !== this.generation) return;
			if (alive && (pid === null || alive.pid === pid)) {
				this.scheduleHealth(generation, HEALTH_EVERY_MS);
				return;
			}
			// Gone, or a different daemon now: connect again from the start.
			if (!alive) {
				this.setState({ phase: "failed", message: `Lost the connection to ${this.opts.url}. Reconnecting…`, remote: { url: this.opts.url }, reason: "unreachable" });
			}
			void this.connect(generation);
		}, delay);
	}
}
