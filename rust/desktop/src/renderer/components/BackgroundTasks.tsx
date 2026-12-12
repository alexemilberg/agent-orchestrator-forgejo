import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Bot, Cog, Square, SquareTerminal } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { BackgroundTask, BackgroundTaskOutputResponse, BackgroundTasksResponse } from "../../shared/bridge";
import { useNow } from "../hooks";
import { api } from "../lib/api";
import { BACKGROUND_POLL_BUSY_MS, backgroundPollMs, backgroundView, taskElapsedMs, taskHint, taskLabel, type BackgroundView } from "../lib/background-tasks";
import { formatDuration } from "../lib/inspector";

/**
 * The work a chat's agent left running in the background (Claude Code's
 * `run_in_background` shells and subagents), for the details rail. Read from
 * the daemon while the rail shows: every 2 s while something runs or the
 * agent works, every 10 s otherwise, and whenever the conversation changes.
 */
export function useBackgroundTasks(
	sessionId: string,
	{ enabled, agentWorking, refreshKey }: { enabled: boolean; agentWorking: boolean; refreshKey: unknown },
): { view: BackgroundView; refresh: () => void } {
	const [reading, setReading] = useState<BackgroundTasksResponse | null>(null);
	const [tick, setTick] = useState(0);
	const view = backgroundView(reading?.sessionId === sessionId ? reading : null);
	const delay = backgroundPollMs(view, agentWorking);

	useEffect(() => {
		if (!enabled) {
			setReading(null);
			return;
		}
		let gone = false;
		void api.getBackgroundTasks(sessionId).then((res) => {
			if (!gone) setReading(res.ok ? res.data : null);
		});
		return () => {
			gone = true;
		};
	}, [sessionId, enabled, refreshKey, tick]);

	useEffect(() => {
		if (!enabled) return;
		const timer = window.setTimeout(() => setTick((n) => n + 1), delay);
		return () => window.clearTimeout(timer);
	}, [sessionId, enabled, delay, tick]);

	return { view, refresh: () => setTick((n) => n + 1) };
}

const KIND_ICON: Record<BackgroundTask["kind"], typeof Cog> = { shell: SquareTerminal, agent: Bot, other: Cog };

const STATE_DOT: Record<BackgroundTask["state"], string> = {
	running: "bg-status-working animate-pulse motion-reduce:animate-none",
	paused: "bg-status-in-review",
	completed: "bg-success",
	failed: "bg-destructive",
	stopped: "bg-passive",
};

export function BackgroundTaskList({ sessionId, view, onChanged }: { sessionId: string; view: BackgroundView; onChanged: () => void }) {
	const now = useNow(view.running.length > 0);
	if (view.running.length === 0 && view.ended.length === 0) {
		return <p className="m-0 px-1.5 text-label text-passive">Nothing running. Commands and subagents the agent runs in the background show up here.</p>;
	}
	return (
		<ul className="m-0 flex list-none flex-col p-0">
			{[...view.running, ...view.ended].map((task) => (
				<TaskRow key={`${task.id}:${task.runId ?? ""}`} sessionId={sessionId} task={task} now={now} onChanged={onChanged} />
			))}
		</ul>
	);
}

function TaskRow({ sessionId, task, now, onChanged }: { sessionId: string; task: BackgroundTask; now: number; onChanged: () => void }) {
	const [open, setOpen] = useState(false);
	const [stopping, setStopping] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const outputId = useId();
	const Icon = KIND_ICON[task.kind];
	const label = taskLabel(task);
	const hint = taskHint(task);
	const elapsed = taskElapsedMs(task, now);
	const running = task.state === "running" || task.state === "paused";
	const hasOutput = task.kind === "shell";
	const stateText = task.state === "running" ? "Running" : task.state[0].toUpperCase() + task.state.slice(1);

	const stop = async () => {
		setStopping(true);
		setError(null);
		const res = await api.stopBackgroundTask(sessionId, task.id);
		setStopping(false);
		// Already ended is not a failure: the list catches up.
		if (!res.ok && res.error.code !== "BACKGROUND_TASK_NOT_STOPPABLE") setError(res.error.message);
		onChanged();
	};

	const body = (
		<>
			<span aria-label={stateText} role="img" className={cn("size-1.5 shrink-0 rounded-full", STATE_DOT[task.state])} />
			<Icon aria-hidden size={12} className="shrink-0 text-muted-foreground" />
			<span className={cn("min-w-0 flex-1 truncate", task.command ? "font-mono text-caption" : undefined, !running && "text-muted-foreground")}>{label}</span>
			{elapsed !== null ? <span className="shrink-0 font-mono text-caption tabular-nums text-passive">{formatDuration(elapsed)}</span> : null}
		</>
	);
	const title = [label, hint, `${stateText}${elapsed !== null ? ` · ${formatDuration(elapsed)}` : ""}`].filter(Boolean).join("\n");
	const rowClass = "flex h-7 min-w-0 flex-1 items-center gap-2 rounded-md px-1.5 text-left text-label";

	return (
		<li className="flex flex-col">
			<div className="flex items-center gap-0.5">
				{hasOutput ? (
					<button
						type="button"
						title={`${title}\n${open ? "Hide" : "Show"} output`}
						aria-expanded={open}
						aria-controls={outputId}
						onClick={() => setOpen((o) => !o)}
						className={cn(rowClass, "outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring")}
					>
						{body}
					</button>
				) : (
					<div title={title} className={rowClass}>
						{body}
					</div>
				)}
				{task.stoppable && running ? (
					<Button variant="destructive-ghost" size="icon-xs" aria-label={`Stop ${label}`} title="Stop" disabled={stopping} onClick={() => void stop()}>
						<Square className="size-2.5 fill-current" />
					</Button>
				) : null}
			</div>
			{error ? (
				<p role="alert" className="m-0 px-1.5 text-label text-destructive">
					{error}
				</p>
			) : null}
			{open && hasOutput ? <TaskOutput id={outputId} sessionId={sessionId} task={task} running={running} /> : null}
		</li>
	);
}

/** The last lines a background shell printed, read again every 2 s while it runs. */
function TaskOutput({ id, sessionId, task, running }: { id: string; sessionId: string; task: BackgroundTask; running: boolean }) {
	const [reading, setReading] = useState<BackgroundTaskOutputResponse | null>(null);
	const [failed, setFailed] = useState<string | null>(null);
	const pre = useRef<HTMLPreElement>(null);
	const pinned = useRef(true);

	useEffect(() => {
		let gone = false;
		let timer: number | undefined;
		const load = async () => {
			const res = await api.getBackgroundTaskOutput(sessionId, task.id);
			if (gone) return;
			if (res.ok) {
				setReading(res.data);
				setFailed(null);
			} else setFailed(res.error.message);
			if (running) timer = window.setTimeout(() => void load(), BACKGROUND_POLL_BUSY_MS);
		};
		void load();
		return () => {
			gone = true;
			window.clearTimeout(timer);
		};
	}, [sessionId, task.id, running]);

	// Follow new output unless the user scrolled up to read.
	useLayoutEffect(() => {
		const el = pre.current;
		if (el && pinned.current) el.scrollTop = el.scrollHeight;
	}, [reading?.output]);

	let note: string | null = null;
	if (failed) note = failed;
	else if (!reading) note = "Loading output…";
	else if (reading.availability === "unavailable") note = "Its output can't be read: the agent is not running or kept none.";
	else if (!reading.output) note = running ? "No output yet." : "It printed nothing.";

	return (
		<div id={id} className="mt-0.5 mb-1.5 ml-5 flex flex-col gap-1">
			{note ? (
				<p className={cn("m-0 text-label", failed ? "text-destructive" : "text-passive")}>{note}</p>
			) : (
				<pre
					ref={pre}
					tabIndex={0}
					aria-label={`Output of ${taskLabel(task)}`}
					onScroll={(e) => {
						const el = e.currentTarget;
						pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
					}}
					className="m-0 max-h-56 overflow-auto rounded-md bg-muted px-2 py-1.5 font-mono text-caption leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere] text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring"
				>
					{reading?.output}
				</pre>
			)}
			{reading?.truncated && !note ? <p className="m-0 text-caption text-passive">Showing the last 200 lines.</p> : null}
		</div>
	);
}
