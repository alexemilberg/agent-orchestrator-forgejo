import { useMemo, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, PanelRight, PanelRightClose, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Pressable } from "@/components/ui/pressable";
import { cn } from "@/lib/utils";
import type { DaemonState } from "../../shared/bridge";
import { useConversation, type SchedulesState } from "../hooks";
import type { Bot, BotTask } from "../lib/bots";
import type { Schedule } from "../lib/schedules";
import { shortcutLabel } from "../lib/shortcuts";
import { clampInspectorWidth, loadInspectorPrefs, saveInspectorPrefs, withWidth } from "../lib/inspector-prefs";
import { buildTimeline, presentTimeline } from "../lib/timeline";
import { BotRoutines } from "./BotRoutines";
import { StopTask, TaskIcon, taskLine } from "./BotTasks";
import { ResizeHandle } from "./ChatInspector";
import { prefsStorage, TimelineItem, ToolGroupRow, WorkBundle, WorkingRow } from "./ChatPage";
import { peekOverlayClass, type PeekOverlay } from "./EdgePeek";
import { Empty, Section } from "./RailSection";
import { openScheduleDialog } from "./ScheduleDialog";

/** The rail's width, the same one the chats' details have. Stored once a drag ends. */
function useRailWidth() {
	const [width, setWidth] = useState(() => loadInspectorPrefs(prefsStorage()).width);
	const latest = useRef(width);
	const resize = (next: number) => {
		latest.current = clampInspectorWidth(next);
		setWidth(latest.current);
	};
	const save = () => {
		const storage = prefsStorage();
		saveInspectorPrefs(storage, withWidth(loadInspectorPrefs(storage), latest.current));
	};
	return { width, resize, save };
}

/** The bot chat's right rail: the bot's routines and tasks, or one task's work. */
export function BotTasksRail({
	bot,
	daemon,
	tasks,
	routines,
	lastRuns,
	taskId,
	onTask,
	peek,
	onPin,
	onClose,
}: {
	bot: Bot;
	daemon: DaemonState;
	tasks: BotTask[];
	routines: Schedule[];
	lastRuns: SchedulesState["lastRuns"];
	/** The task whose work shows; null for the list. */
	taskId: string | null;
	onTask: (id: string | null) => void;
	/** Set while the rail is hidden: it overlays the chat and slides in from the edge (see EdgePeek). */
	peek?: PeekOverlay;
	/** While peeking: keep the rail open. */
	onPin: () => void;
	onClose: () => void;
}) {
	const { width, resize, save } = useRailWidth();
	const task = tasks.find((t) => t.id === taskId);
	return (
		<aside
			ref={peek?.ref}
			aria-label="Activity"
			style={{ width }}
			inert={peek ? !peek.shown : undefined}
			className={cn("flex max-w-[45%] shrink-0 flex-col border-l border-border bg-background", peek ? peekOverlayClass("right", peek.shown) : "relative")}
		>
			<ResizeHandle label="Resize activity" width={width} onResize={resize} onResizeEnd={save} />
			<div className="flex h-9 shrink-0 items-center gap-1 border-b border-border px-2">
				{task ? (
					<Button variant="quiet" size="icon-sm" aria-label="Back to activity" title="Back to activity" onClick={() => onTask(null)}>
						<ChevronLeft />
					</Button>
				) : null}
				<span className="min-w-0 flex-1 truncate px-1 text-control font-medium">{task ? "Task" : "Activity"}</span>
				{/* While peeking, the button keeps the rail open. */}
				{peek ? (
					<Button variant="quiet" size="icon-sm" aria-label="Show activity" aria-expanded={false} title={`Show activity (${shortcutLabel("details")})`} onClick={onPin}>
						<PanelRight />
					</Button>
				) : (
					<Button variant="quiet" size="icon-sm" aria-label="Hide activity" aria-expanded title={`Hide activity (${shortcutLabel("details")})`} onClick={onClose}>
						<PanelRightClose />
					</Button>
				)}
			</div>
			{/* Keyed, so each view starts at its own top. */}
			<div key={task?.id ?? "tasks"} className="min-h-0 flex-1 overflow-y-auto">
				{task ? <TaskWork task={task} daemon={daemon} /> : <Overview bot={bot} tasks={tasks} routines={routines} lastRuns={lastRuns} onTask={onTask} />}
			</div>
		</aside>
	);
}

function Overview({ bot, tasks, routines, lastRuns, onTask }: { bot: Bot; tasks: BotTask[]; routines: Schedule[]; lastRuns: SchedulesState["lastRuns"]; onTask: (id: string) => void }) {
	const [open, setOpen] = useState({ routines: true, tasks: true });
	return (
		<div className="py-2">
			<Section
				title="Routines"
				meta={routines.length ? String(routines.length) : undefined}
				open={open.routines}
				onToggle={() => setOpen({ ...open, routines: !open.routines })}
				action={
					<Button variant="quiet" size="icon-xs" aria-label="New routine" title="New routine" onClick={() => openScheduleDialog({ bot })}>
						<Plus />
					</Button>
				}
			>
				<BotRoutines bot={bot} routines={routines} lastRuns={lastRuns} />
			</Section>
			<Section title="Tasks" meta={tasks.length ? String(tasks.length) : undefined} open={open.tasks} onToggle={() => setOpen({ ...open, tasks: !open.tasks })}>
				<TaskList bot={bot} tasks={tasks} onTask={onTask} />
			</Section>
		</div>
	);
}

/** The bot's tasks, the newest first. */
function TaskList({ bot, tasks, onTask }: { bot: Bot; tasks: BotTask[]; onTask: (id: string) => void }) {
	return (
		<>
			{tasks.length === 0 ? (
				<Empty>Longer work {bot.name} does in the background.</Empty>
			) : (
				<ul className="m-0 flex list-none flex-col p-0">
					{[...tasks].reverse().map((task) => (
						<li key={task.id} className="flex items-center gap-1 rounded-md pr-1 hover:bg-interactive-hover">
							<Pressable onClick={() => onTask(task.id)} className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-1.5 py-1.5">
								<TaskIcon task={task} />
								<span className="flex min-w-0 flex-1 flex-col">
									<span className="truncate text-label">{task.title}</span>
									<span className="truncate text-caption text-muted-foreground">{taskLine(task)}</span>
								</span>
								{task.state === "running" ? null : <ChevronRight aria-hidden size={12} className="shrink-0 text-passive" />}
							</Pressable>
							{task.state === "running" ? <StopTask task={task} /> : null}
						</li>
					))}
				</ul>
			)}
		</>
	);
}

/** A task's own conversation: what it was told, what it does, and its result. */
function TaskWork({ task, daemon }: { task: BotTask; daemon: DaemonState }) {
	const { conversation, error } = useConversation(task.id, daemon);
	const entries = useMemo(() => presentTimeline(buildTimeline(conversation), conversation?.turns ?? []), [conversation]);
	const streaming = conversation?.messages.some((m) => m.streaming) ?? false;
	return (
		<div className="flex flex-col gap-3 p-4">
			<div className="flex items-start gap-2">
				<span className="mt-0.5 flex">
					<TaskIcon task={task} />
				</span>
				<div className="flex min-w-0 flex-1 flex-col">
					<h2 className="m-0 text-control font-medium">{task.title}</h2>
					<span className="text-label text-muted-foreground">{taskLine(task)}</span>
				</div>
				{task.state === "running" ? <StopTask task={task} /> : null}
			</div>
			{error ? (
				<p role="alert" className="m-0 text-label text-destructive">
					{error}
				</p>
			) : null}
			{entries.map((entry) =>
				entry.kind === "work" ? (
					<WorkBundle key={entry.key} items={entry.items} sessionId={task.id} />
				) : entry.kind === "tools" ? (
					<ToolGroupRow key={entry.key} group={entry} sessionId={task.id} />
				) : entry.kind === "files" ? null : (
					<TimelineItem key={entry.key} item={entry} sessionId={task.id} />
				),
			)}
			{task.state === "running" && !task.approvals?.length && conversation && !streaming ? <WorkingRow label="Working" /> : null}
		</div>
	);
}
