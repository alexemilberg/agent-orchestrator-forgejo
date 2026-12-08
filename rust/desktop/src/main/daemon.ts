// Spawns and supervises `aors serve`.
//
// - The app mints the token and hands it over in AORS_TOKEN, so it never
//   needs to read the run file and the token never appears on a command line.
// - `--port 0` lets the daemon pick a free port; it reports the real one on
//   stdout in a single JSON "ready" line.
// - `--exit-on-stdin-close`: the daemon watches the stdin pipe we hold open.
//   If this process dies for any reason the pipe closes and the daemon stops,
//   so it never outlives the app.

import { spawn, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import { createWriteStream, mkdirSync, type WriteStream } from "node:fs";
import path from "node:path";
import type { DaemonRequest, DaemonResponse, DaemonState } from "../shared/bridge";
import { LineTail, parseReadyLine } from "./daemon-protocol";

const READY_TIMEOUT_MS = 15_000;
const STOP_GRACE_MS = 3_000;
const REQUEST_TIMEOUT_MS = 30_000;

export interface DaemonSupervisorOptions {
	/** Resolves the binary; returns an error message when there is none. */
	resolveBinary: () => { path: string } | { error: string };
	/** AORS_HOME for the daemon. */
	home: string;
	/** More environment for the daemon (see daemonExtraEnv). */
	env?: Record<string, string>;
	onState: (state: DaemonState) => void;
}

export class DaemonSupervisor {
	private child: ChildProcess | null = null;
	private token = "";
	private state: DaemonState = { phase: "starting" };
	private log: WriteStream | null = null;
	/** Bumped on every start, so callbacks from an old child are ignored. */
	private generation = 0;

	constructor(private readonly opts: DaemonSupervisorOptions) {}

	getState(): DaemonState {
		return this.state;
	}

	/** Port and token of the ready daemon, for main-process clients only. */
	connection(): { port: number; token: string } | null {
		return this.state.phase === "ready" ? { port: this.state.port, token: this.token } : null;
	}

	private setState(state: DaemonState): void {
		this.state = state;
		this.opts.onState(state);
	}

	start(): void {
		if (this.child) return;
		const generation = ++this.generation;
		this.setState({ phase: "starting" });

		const binary = this.opts.resolveBinary();
		if ("error" in binary) {
			this.setState({ phase: "failed", message: "The daemon could not be found.", detail: binary.error });
			return;
		}

		this.token = randomBytes(32).toString("hex");
		this.closeLog();
		this.log = this.openLog();
		this.log?.write(`\n--- ${new Date().toISOString()} starting ${binary.path}\n`);

		let child: ChildProcess;
		try {
			child = spawn(binary.path, ["serve", "--port", "0", "--exit-on-stdin-close"], {
				env: { ...process.env, ...this.opts.env, AORS_HOME: this.opts.home, AORS_TOKEN: this.token },
				stdio: ["pipe", "pipe", "pipe"],
				windowsHide: true,
			});
		} catch (err) {
			this.setState({ phase: "failed", message: "The daemon could not be started.", detail: String(err) });
			return;
		}
		this.child = child;

		const stderrTail = new LineTail(20);
		let stdoutBuffer = "";
		let ready = false;

		const timer = setTimeout(() => {
			if (ready || generation !== this.generation) return;
			// Retire this child first so its exit does not replace the message.
			this.generation++;
			this.child = null;
			this.setState({
				phase: "failed",
				message: `The daemon did not report ready within ${READY_TIMEOUT_MS / 1000} seconds.`,
				detail: stderrTail.text() || undefined,
			});
			child.kill();
		}, READY_TIMEOUT_MS);

		child.stdout?.setEncoding("utf8");
		child.stdout?.on("data", (chunk: string) => {
			if (ready) return;
			stdoutBuffer += chunk;
			const lines = stdoutBuffer.split("\n");
			stdoutBuffer = lines.pop() ?? "";
			for (const line of lines) {
				const info = parseReadyLine(line);
				if (!info || generation !== this.generation) continue;
				ready = true;
				clearTimeout(timer);
				this.setState({ phase: "ready", pid: info.pid, port: info.port, version: info.version, home: this.opts.home });
				break;
			}
		});

		child.stderr?.setEncoding("utf8");
		child.stderr?.on("data", (chunk: string) => {
			stderrTail.push(chunk);
			this.log?.write(chunk);
		});

		child.on("error", (err) => {
			clearTimeout(timer);
			if (generation !== this.generation) return;
			this.child = null;
			this.setState({ phase: "failed", message: "The daemon could not be started.", detail: err.message });
		});

		child.on("exit", (code, signal) => {
			clearTimeout(timer);
			this.log?.write(`--- exited code=${code} signal=${signal}\n`);
			if (generation !== this.generation) return;
			this.child = null;
			const how = signal ? `signal ${signal}` : `code ${code}`;
			this.setState({
				phase: "failed",
				message: ready ? `The daemon stopped unexpectedly (${how}).` : `The daemon exited before it was ready (${how}).`,
				detail: stderrTail.text() || undefined,
			});
		});
	}

	/** Asks the daemon to stop by closing its stdin; kills it after a grace period. */
	async stop(): Promise<void> {
		const child = this.child;
		// Invalidate the current generation: its exit is expected, not a failure.
		this.generation++;
		this.child = null;
		if (!child || child.exitCode !== null || child.signalCode !== null) {
			this.closeLog();
			return;
		}
		const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
		child.stdin?.end();
		const timedOut = await Promise.race([
			exited.then(() => false),
			new Promise<boolean>((resolve) => setTimeout(() => resolve(true), STOP_GRACE_MS)),
		]);
		if (timedOut) {
			child.kill();
			await exited;
		}
		this.closeLog();
	}

	async restart(): Promise<void> {
		await this.stop();
		this.start();
	}

	async request(req: DaemonRequest): Promise<DaemonResponse> {
		const state = this.state;
		if (state.phase !== "ready") {
			return {
				status: 503,
				ok: false,
				body: { error: "unavailable", code: "DAEMON_NOT_READY", message: "The daemon is not running." },
			};
		}
		const headers: Record<string, string> = { Authorization: `Bearer ${this.token}`, Accept: "application/json" };
		let body: string | undefined;
		if (req.body !== undefined) {
			headers["Content-Type"] = "application/json";
			body = JSON.stringify(req.body);
		}
		try {
			const res = await fetch(`http://127.0.0.1:${state.port}${req.path}`, {
				method: req.method,
				headers,
				body,
				signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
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

	private openLog(): WriteStream | null {
		try {
			const dir = path.join(this.opts.home, "logs");
			mkdirSync(dir, { recursive: true });
			return createWriteStream(path.join(dir, "daemon.log"), { flags: "a" });
		} catch {
			return null;
		}
	}

	private closeLog(): void {
		this.log?.end();
		this.log = null;
	}
}
