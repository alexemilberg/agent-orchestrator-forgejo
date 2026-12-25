import { useMemo, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, PanelRight, PanelRightClose } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Pressable } from "@/components/ui/pressable";
import { cn } from "@/lib/utils";
import type { DaemonState } from "../../shared/bridge";
import { useConversation } from "../hooks";
import type { Bot, BotTask } from "../lib/bots";
import { shortcutLabel } from "../lib/shortcuts";
import { clampInspectorWidth, loadInspectorPrefs, saveInspectorPrefs, withWidth } from "../lib/inspector-prefs";
import { buildTimeline, presentTimeline } from "../lib/timeline";
import { StopTask, TaskIcon, taskLine } from "./BotTasks";
import { ResizeHandle } from "./ChatInspector";
import { prefsStorage, TimelineItem, ToolGroupRow, WorkBundle, WorkingRow } from "./ChatPage";
import { peekOverlayClass, type PeekOverlay } from "./EdgePeek";
import { Empty } from "./RailSection";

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

/** The bot chat's right rail: the bot's tasks, or one task's work. */
export function BotTasksRail({
	bot,
	daemon,
	tasks,
	taskId,
	onTask,
	peek,
	onPin,
	onClose,
}: {
	bot: Bot;
	daemon: DaemonState;
	tasks: BotTask[];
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
			aria-label="Tasks"
			style={{ width }}
			inert={peek ? !peek.shown : undefined}
			className={cn("flex max-w-[45%] shrink-0 flex-col border-l border-border bg-background", peek ? peekOverlayClass("right", peek.shown) : "relative")}
		>
			<ResizeHandle label="Resize tasks" width={width} onResize={resize} onResizeEnd={save} />
			<div className="flex h-9 shrink-0 items-center gap-1 border-b border-border px-2">
				{task ? (
					<Button variant="quiet" size="icon-sm" aria-label="All tasks" title="All tasks" onClick={() => onTask(null)}>
						<ChevronLeft />
					</Button>
				) : null}
				<span className="min-w-0 flex-1 truncate px-1 text-control font-medium">{task ? "Task" : "Tasks"}</span>
				{/* While peeking, the button keeps the rail open. */}
				{peek ? (
					<Button variant="quiet" size="icon-sm" aria-label="Show tasks" aria-expanded={false} title={`Show tasks (${shortcutLabel("details")})`} onClick={onPin}>
						<PanelRight />
					</Button>
				) : (
					<Button variant="quiet" size="icon-sm" aria-label="Hide tasks" aria-expanded title={`Hide tasks (${shortcutLabel("details")})`} onClick={onClose}>
						<PanelRightClose />
					</Button>
				)}
			</div>
			{/* Keyed, so each view starts at its own top. */}
			<div key={task?.id ?? "tasks"} className="min-h-0 flex-1 overflow-y-auto">
				{task ? <TaskWork task={task} daemon={daemon} /> : <TaskList bot={bot} tasks={tasks} onTask={onTask} />}
			</div>
		</aside>
	);
}

/** The bot's tasks, the newest first. */
function TaskList({ bot, tasks, onTask }: { bot: Bot; tasks: BotTask[]; onTask: (id: string) => void }) {
	return (
		<div className="p-1.5">
			{tasks.length === 0 ? (
				<Empty>No tasks yet. Longer work {bot.name} does in the background shows here.</Empty>
			) : (
				<ul className="m-0 flex list-none flex-col p-0">
					{[...tasks].reverse().map((task) => (
						<li key={task.id} className="flex items-center gap-1 rounded-md pr-1 hover:bg-interactive-hover">
							<Pressable onClick={() => onTask(task.id)} className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-1.5 py-1.5">
								<TaskIcon state={task.state} />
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
		</div>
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
					<TaskIcon state={task.state} />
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
			{task.state === "running" && conversation && !streaming ? <WorkingRow label="Working" /> : null}
		</div>
	);
}
