import type { ApiErrorBody, CloneEvent, CloneInput, ClonePreparation, CloneProgress, OrcBridge } from "../../shared/bridge";

const PHASES: Record<string, string> = {
	enumerating_objects: "Enumerating objects",
	counting_objects: "Counting objects",
	compressing_objects: "Compressing objects",
	receiving_objects: "Receiving objects",
	resolving_deltas: "Resolving deltas",
	updating_files: "Checking out files",
	filtering_content: "Filtering content",
	retrying: "Connection failed; retrying",
};

/** One line for the step a clone is on: "Receiving objects · 45%". */
export function cloneStatus(progress: CloneProgress | null): string {
	if (!progress) return "Starting the clone";
	const step = PHASES[progress.phase] ?? "Cloning";
	const parts = [step];
	if (typeof progress.percent === "number") parts.push(`${progress.percent}%`);
	if (progress.attempt > 1 && progress.phase !== "retrying") parts.push(`attempt ${progress.attempt}`);
	return parts.join(" · ");
}

/**
 * The folder a clone of `url` gets, as the daemon names it (the last path
 * segment without `.git`); null while the URL is not one yet.
 */
export function repositoryName(url: string): string | null {
	const value = url.trim();
	if (!value || /\s/.test(value) || value.startsWith("-")) return null;
	let path: string;
	const scp = /^[^/@:\s]+@[^/:\s]+:(.+)$/.exec(value);
	if (scp) {
		path = scp[1];
	} else {
		try {
			const parsed = new URL(value);
			if (!["file:", "git:", "http:", "https:", "ssh:"].includes(parsed.protocol)) return null;
			path = decodeURIComponent(parsed.pathname);
		} catch {
			return null;
		}
	}
	const last = path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? "";
	const name = last.replace(/\.git$/, "");
	if (!name || name === "." || name === ".." || /[\\/<>:"|?*]/.test(name)) return null;
	return name;
}

export type CloneOutcome = { result: ClonePreparation } | { error: ApiErrorBody } | { cancelled: true };

export interface CloneRun {
	done: Promise<CloneOutcome>;
	/** Stops the clone; the daemon removes what it had fetched. */
	cancel(): void;
}

/**
 * Starts a clone through the bridge and follows it. Frames can arrive before
 * the clone's id does, so they are held until it is known.
 */
export function startCloneRun(
	bridge: Pick<OrcBridge, "startClone" | "cancelClone" | "onCloneEvent">,
	daemonId: string,
	input: CloneInput,
	onProgress: (progress: CloneProgress) => void,
): CloneRun {
	let id: string | null = null;
	let settled = false;
	const early: [string, CloneEvent][] = [];
	let resolve!: (outcome: CloneOutcome) => void;
	const done = new Promise<CloneOutcome>((r) => (resolve = r));

	const finish = (outcome: CloneOutcome) => {
		if (settled) return;
		settled = true;
		unsubscribe();
		resolve(outcome);
	};
	const handle = (event: CloneEvent) => {
		if (settled) return;
		if ("progress" in event) onProgress(event.progress);
		else if ("result" in event) finish({ result: event.result });
		else if ("error" in event) finish({ error: event.error });
	};
	const unsubscribe = bridge.onCloneEvent((cloneId, event) => {
		if (id === null) early.push([cloneId, event]);
		else if (cloneId === id) handle(event);
	});

	bridge.startClone(daemonId, input).then(
		(cloneId) => {
			id = cloneId;
			if (settled) {
				// Cancelled before the id came back.
				void bridge.cancelClone(cloneId);
				return;
			}
			for (const [cid, event] of early.splice(0)) if (cid === cloneId) handle(event);
		},
		(err: unknown) => finish({ error: { error: "clone_failed", code: "CLONE_NOT_STARTED", message: err instanceof Error ? err.message : String(err) } }),
	);

	return {
		done,
		cancel: () => {
			if (settled) return;
			if (id !== null) void bridge.cancelClone(id);
			finish({ cancelled: true });
		},
	};
}
