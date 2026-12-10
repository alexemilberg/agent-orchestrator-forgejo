// Ported from the old app (legacy/agent-orchestrator, frontend/src/main/launch-command.ts).
import { spawn, type ChildProcess, type SpawnOptions } from "node:child_process";
import path from "node:path";

type SpawnProcess = (command: string, args: readonly string[], options: SpawnOptions) => ChildProcess;

function windowsBatchArg(value: string): string {
	return `"${value.replaceAll('"', '""')}"`;
}

/** How `command` actually starts: a `.cmd`/`.bat` shim runs through cmd.exe, with cmd's own quoting. */
export function spawnSpec(
	command: string,
	args: readonly string[],
	platform: NodeJS.Platform,
	env: NodeJS.ProcessEnv,
): { command: string; args: readonly string[]; windowsVerbatimArguments?: boolean; viaCmd?: boolean } {
	// Direct cmd.exe launches already carry cmd-quoted command strings; Node's
	// default escaping would add backslashes that cmd.exe reads literally.
	if (platform === "win32" && path.win32.basename(command).toLowerCase() === "cmd.exe") {
		return { command, args, windowsVerbatimArguments: true, viaCmd: true };
	}
	const extension = path.extname(command).toLowerCase();
	if (platform !== "win32" || (extension !== ".cmd" && extension !== ".bat")) return { command, args };
	const interpreter = env.ComSpec || env.COMSPEC || "cmd.exe";
	const commandLine = [command, ...args].map(windowsBatchArg).join(" ");
	return { command: interpreter, args: ["/d", "/s", "/v:off", "/c", `"${commandLine}"`], windowsVerbatimArguments: true, viaCmd: true };
}

/**
 * Starts an app detached from orc. A successful spawn alone is not a
 * successful handoff: a CLI shim can start and exit non-zero at once, so wait
 * briefly for that, then let a still-running app go.
 */
export function launchCommand(
	command: string,
	args: readonly string[],
	cwd: string,
	options: { spawnProcess?: SpawnProcess; settleMs?: number; platform?: NodeJS.Platform; env?: NodeJS.ProcessEnv } = {},
): Promise<void> {
	const spawnProcess = options.spawnProcess ?? spawn;
	const settleMs = options.settleMs ?? 500;
	const spec = spawnSpec(command, args, options.platform ?? process.platform, options.env ?? process.env);

	return new Promise((resolve, reject) => {
		let child: ChildProcess;
		try {
			child = spawnProcess(spec.command, spec.args, {
				cwd,
				...(options.env ? { env: options.env } : {}),
				detached: true,
				stdio: "ignore",
				// A detached cmd.exe gets a console of its own; keep it hidden. The
				// app (or a terminal `start` opens) brings its own window.
				windowsHide: spec.viaCmd === true,
				windowsVerbatimArguments: spec.windowsVerbatimArguments,
			});
		} catch (error) {
			reject(error);
			return;
		}

		let timer: ReturnType<typeof setTimeout> | undefined;
		let settled = false;
		const finish = (error?: Error) => {
			if (settled) return;
			settled = true;
			if (timer) clearTimeout(timer);
			child.removeListener("error", onError);
			child.removeListener("exit", onExit);
			if (error) reject(error);
			else resolve();
		};
		const onError = (error: Error) => finish(error);
		const onExit = (code: number | null, signal: NodeJS.Signals | null) => {
			if (code === 0) finish();
			else finish(new Error(`launcher exited with ${signal ? `signal ${signal}` : `code ${code ?? "unknown"}`}`));
		};

		child.once("error", onError);
		child.once("exit", onExit);
		child.once("spawn", () => {
			timer = setTimeout(() => {
				child.unref();
				finish();
			}, settleMs);
		});
	});
}
