import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChevronRight, LoaderCircle, PanelRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Pressable } from "@/components/ui/pressable";
import { ScrollArea } from "@/components/ui/scroll-area";
import { cn } from "@/lib/utils";
import { daemonOf } from "../../shared/daemon-ids";
import type { ConversationMessage, DaemonState } from "../../shared/bridge";
import { useBotTasks, useConversation, type BotsState, type Daemons, type SchedulesState } from "../hooks";
import { api } from "../lib/api";
import { botLook, botRows, botStamp, botStatus, botStep, resultOf, startsRun, type Bot, type BotTask } from "../lib/bots";
import { isRoutine } from "../lib/schedules";
import { panelShortcut, shortcutLabel } from "../lib/shortcuts";
import { buildTimeline, presentTimeline, queuedMessages, type TimelineEntry } from "../lib/timeline";
import { MessageFiles } from "./Attachments";
import { BotAvatar } from "./BotAvatar";
import { BotTasksRail } from "./BotTasksRail";
import { StopTask, TaskIcon, taskLine } from "./BotTasks";
import { MessageImages } from "./ChatImages";
import { ChatMarkdown } from "./ChatMarkdown";
import { useEdgePeek } from "./EdgePeek";
import { EditBotDialog, type BotDialogView } from "./EditBotDialog";
import { AgentName, ApprovalItem, Banner, Composer, QueuedMessages, TimelineItem, ToolGroupRow, WorkBundle } from "./ChatPage";
import { NewBotPage } from "./NewBotPage";
import { Page } from "./PageLayout";
import { SidebarToggle } from "./SidebarToggle";

const STARTING: DaemonState = { phase: "starting" };

/** Bots mode's page: the open bot's chat, or the page that makes a new one. */
export function BotsPage({ daemons, list, bot, schedules, visible }: { daemons: Daemons; list: BotsState; bot: Bot | null; schedules: SchedulesState; /** The window can be seen: what is on screen counts as read. */ visible: boolean }) {
	const [railOpen, setRailOpen] = useState(false);
	const hasBot = bot !== null;
	useEffect(() => {
		if (!hasBot) return;
		const onKeyDown = (e: KeyboardEvent) => {
			if (panelShortcut(e) !== "details") return;
			e.preventDefault();
			setRailOpen((open) => !open);
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, [hasBot]);
	if (!bot) {
		return list.loaded ? (
			<NewBotPage daemons={(daemons ?? []).filter((d) => list.hosts.includes(d.id))} />
		) : (
			<Page title="Bots">
				<div role="status" className="flex items-center gap-2 text-label text-muted-foreground">
					<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
					Loading bots
				</div>
			</Page>
		);
	}
	const daemon = daemons?.find((d) => d.id === daemonOf(bot.id))?.state ?? STARTING;
	return <BotChat key={bot.id} bot={bot} daemon={daemon} schedules={schedules} visible={visible} railOpen={railOpen} onRail={setRailOpen} />;
}

function BotChat({ bot, daemon, schedules, visible, railOpen, onRail }: { bot: Bot; daemon: DaemonState; schedules: SchedulesState; visible: boolean; railOpen: boolean; onRail: (open: boolean) => void }) {
	const peek = useEdgePeek("right", !railOpen);
	const [dialog, setDialog] = useState<BotDialogView | null>(null);
	const { conversation, error } = useConversation(bot.id, daemon);
	const tasks = useBotTasks(bot.id);
	const routines = useMemo(() => schedules.schedules.filter((s) => isRoutine(s) && s.sessionId === bot.id), [schedules.schedules, bot.id]);
	const rows = useMemo(() => botRows(presentTimeline(buildTimeline(conversation), conversation?.turns ?? []), tasks), [conversation, tasks]);
	// A result waiting for its turn is not the user's message.
	const queued = useMemo(() => queuedMessages(conversation).filter((m) => !resultOf(m)), [conversation]);
	const [openTask, setOpenTask] = useState<string | null>(null);
	const showTask = (id: string) => {
		setOpenTask(id);
		onRail(true);
	};

	const showRoutines = () => {
		setOpenTask(null);
		onRail(true);
	};

	const controller = conversation?.controller ?? "connecting";
	const running = conversation?.turns.find((t) => t.state === "running");
	const starting = controller === "connecting" && conversation !== null && !bot.session.provisionError;
	const streaming = conversation?.messages.some((m) => m.streaming) ?? false;
	const steps = conversation?.activities.filter((a) => a.turnId === running?.id) ?? [];

	// Follow new content only while the reader is already at the bottom.
	const viewport = useRef<HTMLDivElement>(null);
	const atBottom = useRef(true);
	useLayoutEffect(() => {
		const el = viewport.current;
		if (el && atBottom.current) el.scrollTop = el.scrollHeight;
		// The rail opening wraps the text anew.
	}, [conversation, tasks, railOpen]);

	// What is on screen is read, once it is all there.
	const latest = conversation?.latestSequence ?? 0;
	const reads = visible && bot.unread && !running && latest > 0;
	useEffect(() => {
		if (reads) void api.updateBot(bot.id, { readSequence: latest });
	}, [reads, bot.id, latest]);

	const look = botLook(bot);
	return (
		<div ref={peek.anchorRef} className="relative flex min-h-0 flex-1">
			<div className="flex min-w-0 flex-1 flex-col">
				<header className={"page-drag flex h-9 shrink-0 items-center justify-between gap-2 border-b border-border pr-2 pl-1.5"}>
					<div className="flex min-w-0 items-center gap-1.5">
						<SidebarToggle when="closed" />
						<h1 className="m-0 flex min-w-0 text-control font-medium">
							<Pressable aria-haspopup="dialog" title={`${bot.name}'s details`} onClick={() => setDialog("details")} className="flex h-7 min-w-0 items-center gap-1.5 rounded-md px-1.5 hover:bg-interactive-hover">
								<BotAvatar look={look} size={20} status={botStatus(bot)} />
								<span className="truncate">{bot.name}</span>
								{bot.role ? <span className="min-w-0 truncate text-caption font-normal text-muted-foreground">{bot.role}</span> : null}
							</Pressable>
						</h1>
					</div>
					{railOpen ? null : (
						<Button variant="quiet" size="icon-sm" aria-label="Show activity" aria-expanded={false} title={`Show activity (${shortcutLabel("details")})`} onClick={() => onRail(true)}>
							<PanelRight />
						</Button>
					)}
				</header>

				<ScrollArea
					viewportRef={viewport}
					onViewportScroll={(e) => {
						const el = e.currentTarget;
						atBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
					}}
					className="min-h-0 flex-1"
				>
					<AgentName.Provider value={bot.name}>
						<div className="mx-auto flex w-full max-w-[720px] flex-col gap-1.5 px-6 py-6">
							{bot.session.provisionError ? (
								<Banner tone="error" title={`${bot.name} could not start.`}>
									<pre className="m-0 max-h-48 overflow-auto font-mono text-caption whitespace-pre-wrap text-muted-foreground">{bot.session.provisionError}</pre>
								</Banner>
							) : null}
							{error ? <Banner tone="error" title={error} /> : null}
							{conversation && rows.length === 0 && queued.length === 0 ? (
								<div className="flex flex-col items-center gap-3 pt-[16vh] text-center">
									<BotAvatar look={look} size={72} lively />
									<p className="m-0 text-heading-sm font-semibold">What should {bot.name} do?</p>
									<p className="m-0 max-w-[380px] text-label text-muted-foreground">Longer work runs in the background, so you can go on talking. Bots can search the web and keep files of their own.</p>
								</div>
							) : null}
							{rows.map((row, i) => (
								<div key={row.key} className="flex flex-col">
									{startsRun(rows, i) ? <time className={cn("pb-3 text-center text-caption text-passive", i > 0 && "pt-5")}>{botStamp(row.at)}</time> : null}
									{row.kind === "task" ? (
										<TaskCard task={row.task} onOpen={() => showTask(row.task.id)} />
									) : row.kind === "result" ? (
										<ResultLine task={tasks.find((t) => t.id === `${daemonOf(bot.id)}:${row.taskId}`)} failed={row.state === "failed"} onOpen={showTask} />
									) : row.kind === "note" ? (
										<p className="m-0 flex justify-center py-1.5 text-label text-muted-foreground">
											<Pressable onClick={() => (row.note.about === "memory" ? setDialog("memory") : showRoutines())} className="rounded-sm hover:text-foreground hover:underline">
												{row.note.text}
											</Pressable>
										</p>
									) : (
										<Entry entry={row.entry} bot={bot} running={running?.id} />
									)}
								</div>
							))}
							{(running && !streaming) || starting ? (
								<div role="status" className="flex items-center gap-2 pt-1.5 text-label text-muted-foreground">
									<BotAvatar look={look} size={24} status="working" />
									<span className="min-w-0 truncate">{running ? botStep(steps) : "Waking up"}</span>
								</div>
							) : null}
							{tasks.map((task) => (task.approvals?.length ? <TaskAsks key={task.id} task={task} onOpen={() => showTask(task.id)} /> : null))}
							{queued.length > 0 ? <QueuedMessages messages={queued} behindTurn={running !== undefined} /> : null}
						</div>
					</AgentName.Provider>
				</ScrollArea>

				<Composer
					sessionId={bot.id}
					busy={controller === "busy"}
					disabledReason={null}
					placeholder={`Message ${bot.name}`}
					harness={bot.session.harness}
					plain
					autoFocus
					conversation={conversation}
					online={daemon.phase === "ready"}
				/>
			</div>
			{/* Hidden, the rail mounts once it first peeks from the right edge, then slides out and back. */}
			{railOpen || peek.mounted ? (
				<BotTasksRail
					peek={railOpen ? undefined : { shown: peek.shown, ref: peek.panelRef }}
					onPin={() => onRail(true)}
					bot={bot}
					daemon={daemon}
					tasks={tasks}
					routines={routines}
					lastRuns={schedules.lastRuns}
					taskId={openTask}
					onTask={setOpenTask}
					onClose={() => onRail(false)}
				/>
			) : null}
			<EditBotDialog bot={dialog ? bot : null} view={dialog ?? undefined} onClose={() => setDialog(null)} />
		</div>
	);
}

/** One thing in the bot's own conversation. Its steps show folded, once they are over. */
function Entry({ entry, bot, running }: { entry: TimelineEntry; bot: Bot; running?: string }) {
	switch (entry.kind) {
		case "message":
			return <Message message={entry.message} sessionId={bot.id} />;
		case "work":
			return (
				<div className="py-1">
					<WorkBundle items={entry.items} sessionId={bot.id} />
				</div>
			);
		case "tools":
			// While it works, the line at the bottom says what it does.
			return entry.items[0]?.activity.turnId === running ? null : <ToolGroupRow group={entry} sessionId={bot.id} />;
		case "activity":
			return entry.activity.turnId === running && running !== undefined && entry.activity.activityKind !== "approval" ? null : <TimelineItem item={entry} sessionId={bot.id} />;
		case "turn-end":
			return <TimelineItem item={entry} sessionId={bot.id} />;
		case "files":
			return null;
	}
}

function Message({ message, sessionId }: { message: ConversationMessage; sessionId: string }) {
	if (message.role === "assistant") {
		if (!message.text.trim()) return null;
		return (
			<div className="max-w-[85%] min-w-0 self-start rounded-lg bg-card px-3 py-2">
				<ChatMarkdown text={message.text} streaming={message.streaming} />
			</div>
		);
	}
	return (
		<div className="my-1.5 flex flex-col gap-1.5">
			<MessageImages sessionId={sessionId} message={message} />
			<MessageFiles message={message} />
			{message.text.trim() ? <div className="max-w-[85%] self-end rounded-lg bg-primary px-3 py-2 text-body break-words whitespace-pre-wrap text-primary-foreground">{message.text}</div> : null}
		</div>
	);
}

/** Work the bot handed out, where it did: a click shows its steps in the rail. */
function TaskCard({ task, onOpen }: { task: BotTask; onOpen: () => void }) {
	return (
		<div className="my-1 flex w-80 max-w-[85%] items-center gap-1 self-start rounded-lg bg-card pr-2 hover:bg-secondary">
			<Pressable onClick={onOpen} className="flex min-w-0 flex-1 items-center gap-2.5 rounded-lg py-2 pl-3" title={`${task.title}: show its steps`}>
				<TaskIcon task={task} />
				<span className="flex min-w-0 flex-1 flex-col">
					<span className="truncate text-control font-medium">{task.title}</span>
					<span className="truncate text-label text-muted-foreground">{taskLine(task)}</span>
				</span>
				{task.state === "running" ? null : <ChevronRight aria-hidden size={14} className="shrink-0 text-passive" />}
			</Pressable>
			{task.state === "running" ? <StopTask task={task} /> : null}
		</div>
	);
}

/** What a background task waits for: answered here, where the user is, not in the task. */
function TaskAsks({ task, onOpen }: { task: BotTask; onOpen: () => void }) {
	return (
		<section aria-label={`${task.title} needs your OK`} className="flex flex-col gap-1.5 pt-3">
			<Pressable onClick={onOpen} title="Show its steps" className="self-start rounded-sm text-label text-muted-foreground hover:text-foreground hover:underline">
				{task.title}
			</Pressable>
			{task.approvals?.map((activity) => (
				<ApprovalItem key={activity.id} activity={activity} sessionId={task.id} />
			))}
		</section>
	);
}

/** Where a task's result came in; what the bot makes of it follows. */
function ResultLine({ task, failed, onOpen }: { task?: BotTask; failed: boolean; onOpen: (id: string) => void }) {
	return (
		<p className="m-0 flex items-center justify-center gap-1 py-2.5 text-label text-muted-foreground">
			{task ? (
				<Pressable onClick={() => onOpen(task.id)} className="min-w-0 truncate rounded-sm text-foreground hover:underline">
					{task.title}
				</Pressable>
			) : (
				"A task"
			)}
			<span className="shrink-0">{failed ? "failed" : "finished"}</span>
		</p>
	);
}
