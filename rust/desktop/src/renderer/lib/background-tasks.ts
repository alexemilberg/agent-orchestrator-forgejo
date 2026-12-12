import type { BackgroundTask, BackgroundTasksResponse } from "../../shared/bridge";

/** How often the rail asks again while something runs, or the agent is working and may start something. */
export const BACKGROUND_POLL_BUSY_MS = 2_000;
/** How often it asks while nothing runs: a turn's own changes also trigger a reading. */
export const BACKGROUND_POLL_IDLE_MS = 10_000;

/** What the rail shows: running work first in the order it started, then what ended, newest first. */
export interface BackgroundView {
	/** The agent reports its background work (Claude Code with its agent running). */
	available: boolean;
	running: BackgroundTask[];
	ended: BackgroundTask[];
}

export function backgroundView(reading: BackgroundTasksResponse | null): BackgroundView {
	const tasks = reading?.tasks ?? [];
	const started = (t: BackgroundTask) => Date.parse(t.startedAt ?? "") || 0;
	const ended = (t: BackgroundTask) => Date.parse(t.endedAt ?? "") || 0;
	return {
		available: reading?.availability === "ready" || reading?.availability === "partial",
		running: tasks.filter((t) => t.state === "running" || t.state === "paused").sort((a, b) => started(a) - started(b)),
		ended: tasks.filter((t) => t.state !== "running" && t.state !== "paused").sort((a, b) => ended(b) - ended(a)),
	};
}

/** The task's name in a row: its command line, else what the agent called it. */
export function taskLabel(task: BackgroundTask): string {
	return task.command?.trim() || task.description.trim() || task.id;
}

/** A second line, when the agent's description says more than the command does. */
export function taskHint(task: BackgroundTask): string | undefined {
	const description = task.description.trim();
	return task.command?.trim() && description && description !== task.command.trim() ? description : undefined;
}

/** How long it ran, or has run so far. `null` without a start time. */
export function taskElapsedMs(task: BackgroundTask, now: number): number | null {
	const start = Date.parse(task.startedAt ?? "");
	if (Number.isNaN(start)) return null;
	const end = task.endedAt ? Date.parse(task.endedAt) : now;
	return Math.max(0, (Number.isNaN(end) ? now : end) - start);
}

export function backgroundPollMs(view: BackgroundView, agentWorking: boolean): number {
	return view.running.length > 0 || agentWorking ? BACKGROUND_POLL_BUSY_MS : BACKGROUND_POLL_IDLE_MS;
}
