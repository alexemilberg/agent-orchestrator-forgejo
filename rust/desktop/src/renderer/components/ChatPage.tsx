import {
	createContext,
	useContext,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
	type ClipboardEvent,
	type DragEvent,
	type KeyboardEvent,
	type ReactNode,
} from "react";
import {
	ArrowUp,
	Ban,
	Brain,
	Check,
	ChevronRight,
	Circle,
	CircleAlert,
	CircleCheck,
	CircleDot,
	Clock,
	FileDiff,
	GitCommitHorizontal,
	FilePen,
	Info,
	ListChecks,
	PanelRight,
	LoaderCircle,
	ShieldCheck,
	ShieldX,
	Square,
	SquareTerminal,
	Wrench,
	X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { AgentQuestions } from "./AgentQuestions";
import { approvalQuestions } from "../lib/agent-questions";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tab, TabStrip } from "@/components/ui/tab";
import { cn } from "@/lib/utils";
import type { ConversationActivity, ConversationMessage, ConversationSnapshot, ConversationTurn, DaemonState, SessionView, TurnSettings } from "../../shared/bridge";
import { isRemote, useConversation, useModels } from "../hooks";
import { daemonOf } from "../../shared/daemon-ids";
import { buildTimeline, groupToolCalls, presentTimeline, queuedMessages, workLabel, type TimelineItem, type ToolGroup } from "../lib/timeline";
import { getBridge } from "../bridge";
import { api } from "../lib/api";
import { worktreeOutcome } from "../lib/workspace";
import { isPlainChat } from "../lib/app-mode";
import { panelShortcut, shortcutLabel } from "../lib/shortcuts";
import { CHAT_TAB, NO_TABS, closeTab, fileName, isAmbiguous, openCommit, openDiff, scopeLabel, selectTab, type ChatTabs, type CommitTab, type DiffTab } from "../lib/chat-tabs";
import { displayPath } from "../lib/inspector";
import { shortSha } from "../lib/workspace-git";
import { CommitPanel } from "./CommitDiffView";
import { FileDiffView } from "./FileDiffView";
import { OpenInButton } from "./OpenInButton";
import { useSlashMenu } from "./SlashCommandMenu";
import {
	clampInspectorWidth,
	loadInspectorPrefs,
	railView,
	saveInspectorPrefs,
	withSectionToggled,
	withSessionOpen,
	withTab,
	withWidth,
	type InspectorPrefsFile,
	type InspectorSection,
	type RailTab,
	type RailView,
} from "../lib/inspector-prefs";
import { ChatInspector } from "./ChatInspector";
import { useEdgePeek } from "./EdgePeek";
import { ChatMarkdown } from "./ChatMarkdown";
import { harnessName } from "../lib/composer-settings";
import { AgentModelPicker, PermissionPicker, PlanPill } from "./ComposerSettings";
import { ComposerImages, MessageImages, rememberSentImages } from "./ChatImages";
import { MAX_IMAGES, droppedImages, pastedImages, takeUpTo, toAttachment, type ImageAttachment } from "../lib/attachments";
import { ContextMeter } from "./ContextMeter";
import { SessionGlyph, sessionTitle, statusText } from "./SessionStatus";
import { SidebarToggle, useHeaderSidebarToggle } from "./SidebarToggle";
import { TurnFiles } from "./TurnFiles";

type Item = TimelineItem;

/** The chat's agent by name, for the parts of the timeline that speak of it. */
const AgentName = createContext("Claude Code");

export function ChatPage({ session, daemon }: { session: SessionView; daemon: DaemonState }) {
	const { conversation, error } = useConversation(session.id, daemon);
	const items = useMemo(() => buildTimeline(conversation), [conversation]);
	const entries = useMemo(() => presentTimeline(items, conversation?.turns ?? []), [items, conversation?.turns]);
	const queued = useMemo(() => queuedMessages(conversation), [conversation]);
	const controller = conversation?.controller ?? "connecting";
	const busy = controller === "busy";
	const running = conversation?.turns.some((t) => t.state === "running") ?? false;
	const waitingOnApproval = conversation?.activities.some((a) => a.activityKind === "approval" && a.status === "pending") ?? false;

	// Follow new content only while the reader is already at the bottom.
	const scroller = useRef<HTMLDivElement>(null);
	const atBottom = useRef(true);
	useLayoutEffect(() => {
		const el = scroller.current;
		if (el && atBottom.current) el.scrollTop = el.scrollHeight;
	}, [conversation]);

	// Only an ended chat refuses messages. Without a running agent (after a
	// restart or a crash) a message starts it again and resumes the chat.
	const disabledReason = session.isTerminated ? "This chat is done." : null;
	const asleep = controller === "hibernated" || controller === "stopped";
	const hasHistory = (conversation?.messages.length ?? 0) > 1;
	// A plain chat is Claude, not the coding agent.
	const agentName = isPlainChat(session) ? "Claude" : harnessName(session.harness);
	const placeholder = asleep
		? "Send a message to resume this chat"
		: busy
			? "Send another message (it waits for this turn)"
			: `Message ${agentName}`;

	// A plain chat has no worktree, files or permission modes: no details rail, no "open in".
	const plain = isPlainChat(session);
	const rail = useSessionRail(session.id, session.createdAt);
	const peek = useEdgePeek("right", !plain && !rail.open);
	const headerToggle = useHeaderSidebarToggle();
	// Why opening the worktree in an app failed; cleared on the next try or another chat.
	const [openError, setOpenError] = useState<string | null>(null);
	useEffect(() => setOpenError(null), [session.id]);

	const root = session.workspacePath ?? session.workspace?.path;
	const [tabs, setTabs] = useChatTabs(session.id);
	const activeTab = tabs.tabs.find((t) => t.key === tabs.active);
	// Diff tabs load again when the chat's edits change.
	const editsKey = useMemo(
		() =>
			(conversation?.activities ?? [])
				.filter((a) => a.activityKind === "file_change")
				.map((a) => `${a.id}:${a.revision}:${a.status}`)
				.join(","),
		[conversation?.activities],
	);
	// Any finished step (a command may commit) or turn can change what git says.
	const gitKey = useMemo(
		() =>
			[
				...(conversation?.activities ?? []).filter((a) => a.activityKind !== "reasoning" && a.activityKind !== "plan").map((a) => `${a.id}:${a.status}`),
				...(conversation?.turns ?? []).map((t) => `${t.id}:${t.state}`),
			].join(","),
		[conversation?.activities, conversation?.turns],
	);
	const openUncommitted = (path: string) => setTabs((s) => openDiff(s, { path, display: path, uncommitted: true }));
	const openFile = (path: string, turnId?: string) => {
		const index = turnId ? (conversation?.turns.findIndex((t) => t.id === turnId) ?? -1) : -1;
		setTabs((s) => openDiff(s, { path, display: displayPath(path, root), turnId, turnNumber: index >= 0 ? index + 1 : undefined }));
	};

	// A jump from the rail while a diff shows goes back to the chat first.
	const pendingJump = useRef<string | null>(null);
	useEffect(() => {
		if (tabs.active !== CHAT_TAB) return;
		const el = scroller.current;
		if (el && atBottom.current) el.scrollTop = el.scrollHeight;
		const id = pendingJump.current;
		pendingJump.current = null;
		if (id) jumpTo(id);
	}, [tabs.active]);
	const jumpFromRail = (activityId: string) => {
		if (tabs.active === CHAT_TAB) return jumpTo(activityId);
		pendingJump.current = activityId;
		setTabs((s) => selectTab(s, CHAT_TAB));
	};

	// From the rail: bring that step into view, open its output, and flash it.
	const jumpTo = (activityId: string) => {
		const root = scroller.current;
		const el = root?.querySelector<HTMLElement>(`[data-activity-id="${CSS.escape(activityId)}"]`);
		if (!el || !root) return;
		// The step may sit inside the turn's folded work, and its own output is a disclosure too.
		for (let node: HTMLElement | null = el; node && node !== root; node = node.parentElement) {
			if (node instanceof HTMLDetailsElement) node.open = true;
		}
		el.scrollIntoView({ block: "center", behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
		el.animate([{ backgroundColor: "var(--color-interactive-active)" }, { backgroundColor: "transparent" }], { duration: 1200, easing: "ease-out" });
	};

	return (
		<div ref={peek.anchorRef} className="relative flex min-h-0 flex-1">
			<div className="flex min-w-0 flex-1 flex-col">
				<header className={cn("page-drag flex h-9 shrink-0 items-center justify-between gap-2 border-b border-border pr-2", headerToggle ? "pl-1.5" : "pl-0")}>
					<div className="flex h-full min-w-0 flex-1 items-center gap-1">
						<SidebarToggle when="closed" />
						<TabStrip label="Chat tabs" className="flex-1">
							<Tab
								active={tabs.active === CHAT_TAB}
								onSelect={() => setTabs((s) => selectTab(s, CHAT_TAB))}
								title={[sessionTitle(session), session.branch, statusText(session)].filter(Boolean).join(" · ")}
								pinned
								// Gives way to the diff tabs, down to a floor; then the strip scrolls under it.
								className="min-w-40 max-w-[min(26rem,60%)] shrink"
							>
								<SessionGlyph session={session} />
								<span className="min-w-12 shrink truncate text-control font-medium">{sessionTitle(session)}</span>
								{session.branch ? <span className="min-w-0 max-w-[45%] shrink-[40] truncate font-mono text-caption text-muted-foreground">{session.branch}</span> : null}
								<span className="min-w-0 shrink-[200] truncate text-caption text-muted-foreground">{statusText(session)}</span>
							</Tab>
							{tabs.tabs.map((tab) => {
								const button = {
									active: tabs.active === tab.key,
									onSelect: () => setTabs((s) => selectTab(s, tab.key)),
									onClose: () => setTabs((s) => closeTab(s, tab.key)),
								};
								return "commit" in tab ? <CommitTabButton key={tab.key} tab={tab} {...button} /> : <DiffTabButton key={tab.key} tab={tab} ambiguous={isAmbiguous(tabs, tab)} {...button} />;
							})}
						</TabStrip>
					</div>
					<div className="flex shrink-0 items-center gap-1">
						{plain ? null : <OpenInButton session={session} onError={setOpenError} />}
						{/* While the rail shows, its own header has the hide button. */}
						{!plain && !rail.open ? (
							<Button variant="quiet" size="icon-sm" aria-label="Show details" aria-expanded={false} title={`Show details (${shortcutLabel("details")})`} onClick={() => rail.setOpen(true)}>
								<PanelRight />
							</Button>
						) : null}
					</div>
				</header>
				{openError ? (
					<div className="mx-auto w-full max-w-[720px] shrink-0 px-6 pt-4">
						<Banner tone="error" title={openError} onDismiss={() => setOpenError(null)} />
					</div>
				) : null}
				{/* The chat stays mounted under a diff tab, so its scroll and draft survive. */}
				<div className="relative flex min-h-0 flex-1 flex-col">
					<div inert={activeTab !== undefined} className="flex min-h-0 flex-1 flex-col">
						<WorktreeNote session={session} />

						<ScrollArea
							viewportRef={scroller}
							onViewportScroll={(e) => {
								const el = e.currentTarget;
								atBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
							}}
							className="min-h-0 flex-1"
						>
							<div className="mx-auto flex w-full max-w-[720px] flex-col gap-3 px-6 py-6">
								{session.provisionError ? (
									<Banner tone="error" title="The agent did not start.">
										<pre className="m-0 max-h-48 overflow-auto font-mono text-caption whitespace-pre-wrap text-muted-foreground">{session.provisionError}</pre>
									</Banner>
								) : null}
								{error ? <Banner tone="error" title={error} /> : null}
								<AgentName.Provider value={agentName}>
									{entries.map((entry) =>
										entry.kind === "work" ? (
											<WorkBundle key={entry.key} items={entry.items} sessionId={session.id} />
										) : entry.kind === "tools" ? (
											<ToolGroupRow key={entry.key} group={entry} sessionId={session.id} />
										) : entry.kind === "files" ? (
											<TurnFiles key={entry.key} files={entry.files} root={root} onOpen={(file) => openFile(file.path, entry.turnId)} />
										) : (
											<TimelineItem key={entry.key} item={entry} sessionId={session.id} />
										),
									)}
								</AgentName.Provider>
								{controller === "connecting" && !session.provisionError ? <WorkingRow label={`${hasHistory ? "Resuming" : "Starting"} ${agentName}`} /> : null}
								{running && !waitingOnApproval && !items.some((i) => i.kind === "message" && i.message.streaming) ? <WorkingRow label="Working" /> : null}
								{queued.length > 0 ? (
									<AgentName.Provider value={agentName}>
										<QueuedMessages messages={queued} behindTurn={running} />
									</AgentName.Provider>
								) : null}
							</div>
						</ScrollArea>

						<Composer
							sessionId={session.id}
							busy={busy}
							disabledReason={disabledReason}
							placeholder={placeholder}
							harness={session.harness}
							plain={plain}
							conversation={conversation}
							online={daemon.phase === "ready"}
						/>
					</div>
					{tabs.tabs.map((tab) => ("commit" in tab ? <CommitPanel key={`${session.id} ${tab.key}`} sessionId={session.id} tab={tab} active={tab === activeTab} /> : null))}
					{activeTab && !("commit" in activeTab) ? (
						<div role="tabpanel" aria-label={`${activeTab.display}, ${scopeLabel(activeTab)}`} className="absolute inset-0 z-10 flex flex-col bg-background">
							<FileDiffView key={activeTab.key} sessionId={session.id} tab={activeTab} refreshKey={activeTab.uncommitted ? gitKey : editsKey} />
						</div>
					) : null}
				</div>
			</div>
			{/* Hidden, the rail mounts once it first peeks from the right edge, then slides out and back. */}
			{!plain && (rail.open || peek.mounted) ? (
				<ChatInspector
					peek={rail.open ? undefined : { shown: peek.shown, ref: peek.panelRef }}
					onPin={() => rail.setOpen(true)}
					session={session}
					conversation={conversation}
					width={rail.width}
					tab={rail.tab}
					onSelectTab={rail.setTab}
					sections={rail.sections}
					onToggleSection={rail.toggleSection}
					onResize={rail.setWidth}
					onResizeEnd={rail.saveWidth}
					onJump={jumpFromRail}
					onOpenFile={(path) => openFile(path)}
					onOpenUncommitted={openUncommitted}
					onOpenCommit={(commit) => setTabs((s) => openCommit(s, commit))}
					gitKey={gitKey}
					onClose={() => rail.setOpen(false)}
				/>
			) : null}
		</div>
	);
}

function prefsStorage(): Storage | null {
	try {
		if (typeof window === "undefined" || !window.localStorage) return null;
		return window.localStorage;
	} catch {
		return null;
	}
}

/**
 * This chat's details rail: whether it is open, which view and which
 * sections it shows, and the shared width. All but the width are read again when the chat
 * changes, so one chat cannot carry another's rail across.
 */
function useSessionRail(sessionId: string, createdAt: string) {
	const chat = { id: sessionId, createdAt };
	const [view, setView] = useState<RailView>(() => railView(loadInspectorPrefs(prefsStorage()), chat));
	const latest = useRef(view);
	const shown = useRef(sessionId);
	if (shown.current !== sessionId) {
		shown.current = sessionId;
		const next = railView(loadInspectorPrefs(prefsStorage()), chat);
		latest.current = next;
		setView(next);
	} else {
		latest.current = view;
	}

	const commit = (change: (prefs: InspectorPrefsFile) => InspectorPrefsFile, next: RailView) => {
		const storage = prefsStorage();
		const prev = loadInspectorPrefs(storage);
		const stored = change(prev);
		if (stored !== prev) saveInspectorPrefs(storage, stored);
		latest.current = next;
		setView(next);
	};

	const setOpen = (open: boolean) => {
		if (latest.current.open === open) return;
		commit((prefs) => withSessionOpen(prefs, chat, open), { ...latest.current, open });
	};
	// Ctrl+Shift+B (Shift+Cmd+B on macOS) shows or hides the rail.
	const toggleOpen = useRef(() => {});
	toggleOpen.current = () => setOpen(!latest.current.open);
	useEffect(() => {
		const onKeyDown = (e: globalThis.KeyboardEvent) => {
			if (panelShortcut(e) !== "details") return;
			e.preventDefault();
			toggleOpen.current();
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, []);
	const setTab = (tab: RailTab) => commit((prefs) => withTab(prefs, chat, tab), { ...latest.current, tab });
	const toggleSection = (section: InspectorSection) => {
		const sections = { ...latest.current.sections, [section]: !latest.current.sections[section] };
		commit((prefs) => withSectionToggled(prefs, chat, section), { ...latest.current, sections });
	};
	// A drag updates the width live and stores it once, when the drag ends.
	const setWidth = (width: number) => {
		const next = clampInspectorWidth(width);
		if (next === latest.current.width) return;
		const view = { ...latest.current, width: next };
		latest.current = view;
		setView(view);
	};
	const saveWidth = () => {
		const storage = prefsStorage();
		const prev = loadInspectorPrefs(storage);
		const stored = withWidth(prev, latest.current.width);
		if (stored !== prev) saveInspectorPrefs(storage, stored);
	};

	return { open: view.open, width: view.width, tab: view.tab, sections: view.sections, setOpen, setTab, toggleSection, setWidth, saveWidth };
}

/** Each chat's tabs for this run of the app, so leaving a chat and coming back keeps them. */
const tabsByChat = new Map<string, ChatTabs>();

function useChatTabs(sessionId: string): [ChatTabs, (change: (state: ChatTabs) => ChatTabs) => void] {
	const [state, setState] = useState<ChatTabs>(() => tabsByChat.get(sessionId) ?? NO_TABS);
	const update = (change: (state: ChatTabs) => ChatTabs) =>
		setState((prev) => {
			const next = change(prev);
			tabsByChat.set(sessionId, next);
			return next;
		});
	return [state, update];
}

function DiffTabButton({
	tab,
	active,
	ambiguous,
	onSelect,
	onClose,
}: {
	tab: DiffTab;
	active: boolean;
	/** Another open tab has the same file name: say which folder or turn this one is. */
	ambiguous: boolean;
	onSelect: () => void;
	onClose: () => void;
}) {
	const name = fileName(tab.display);
	return (
		<Tab active={active} onSelect={onSelect} onClose={onClose} closeLabel={`Close ${name}`} title={`${tab.display} · ${scopeLabel(tab)}`} className="max-w-60">
			<FileDiff aria-hidden size={14} className="shrink-0" />
			<span className="min-w-0 truncate font-mono text-caption">{name}</span>
			{ambiguous ? <span className="shrink-0 text-caption text-passive">{scopeLabel(tab)}</span> : null}
		</Tab>
	);
}

function CommitTabButton({ tab, active, onSelect, onClose }: { tab: CommitTab; active: boolean; onSelect: () => void; onClose: () => void }) {
	const { sha, subject } = tab.commit;
	return (
		<Tab active={active} onSelect={onSelect} onClose={onClose} closeLabel={`Close commit ${shortSha(sha)}`} title={`${shortSha(sha)} · ${subject}`} className="max-w-60">
			<GitCommitHorizontal aria-hidden size={14} className="shrink-0" />
			<span className="min-w-0 truncate text-label">{subject}</span>
		</Tab>
	);
}

function WorktreeNote({ session }: { session: SessionView }) {
	const outcome = worktreeOutcome(session);
	const [error, setError] = useState<string | null>(null);
	const remote = isRemote(session.id);
	if (!outcome) return null;
	const open = async () => {
		if (!outcome.folder) return;
		setError(null);
		const res = await getBridge().openPath(daemonOf(session.id), outcome.folder);
		if (!res.ok) setError(res.message ?? "Could not open the folder.");
	};
	return (
		<div className="mx-auto w-full max-w-[720px] shrink-0 px-6 pt-4">
			<Banner tone="info" title={outcome.message}>
				{outcome.folder && !remote ? (
					<div className="flex flex-col items-start gap-1.5 pl-6">
						<Button variant="secondary" size="sm" onClick={() => void open()}>
							Open folder
						</Button>
						{error ? (
							<p role="alert" className="m-0 text-label text-destructive">
								{error}
							</p>
						) : null}
					</div>
				) : null}
			</Banner>
		</div>
	);
}

function WorkingRow({ label }: { label: string }) {
	return (
		<div role="status" className="flex items-center gap-2 text-label text-muted-foreground">
			<LoaderCircle aria-hidden size={14} className="animate-spin text-status-working motion-reduce:animate-none" />
			{label}
		</div>
	);
}

/**
 * Messages sent while the agent works. They wait in the daemon and the agent
 * reads them only when their turn starts, so they do not steer the running
 * one. Each moves into the timeline as its turn begins.
 */
function QueuedMessages({ messages, behindTurn }: { messages: ConversationMessage[]; behindTurn: boolean }) {
	const agentName = useContext(AgentName);
	const note = behindTurn ? `${agentName} reads ${messages.length === 1 ? "this" : "these"} after the current turn` : `Waiting for ${agentName}`;
	return (
		<div role="status" aria-label="Queued messages" className="flex flex-col items-end gap-1.5">
			{messages.map((m) => (
				<div key={m.id} className="max-w-[85%] rounded-lg border border-dashed border-border px-3 py-2 text-body whitespace-pre-wrap text-muted-foreground">
					{m.text}
				</div>
			))}
			<div className="flex items-center gap-1.5 text-caption text-muted-foreground">
				<Clock aria-hidden size={12} className="shrink-0" />
				{messages.length > 1 ? `${messages.length} queued` : "Queued"} · {note}
			</div>
		</div>
	);
}

function Banner({ tone, title, onDismiss, children }: { tone: "error" | "info"; title: string; onDismiss?: () => void; children?: ReactNode }) {
	return (
		<div role={tone === "error" ? "alert" : "status"} className="flex flex-col gap-1.5 rounded-md bg-card px-3 py-2.5">
			<div className="flex items-start gap-2 text-body">
				<CircleAlert aria-hidden size={16} className={cn("mt-0.5 shrink-0", tone === "error" ? "text-destructive" : "text-muted-foreground")} />
				<span className="min-w-0 flex-1">{title}</span>
				{onDismiss ? (
					<Button variant="quiet" size="icon-xs" aria-label="Dismiss" title="Dismiss" onClick={onDismiss} className="-my-0.5 -mr-1 [&_svg]:size-3.5">
						<X />
					</Button>
				) : null}
			</div>
			{children}
		</div>
	);
}

function WorkBundle({ items, sessionId }: { items: TimelineItem[]; sessionId: string }) {
	return (
		<details className="group/work text-label text-muted-foreground">
			<summary className="flex cursor-pointer list-none items-center gap-1.5 rounded-sm outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden">
				<ChevronRight aria-hidden size={14} className="shrink-0 transition-transform group-open/work:rotate-90 motion-reduce:transition-none" />
				{workLabel(items)}
			</summary>
			<div className="mt-2 ml-1.5 flex flex-col gap-2 border-l border-border pl-3">
				{groupToolCalls(items).map((entry) =>
					entry.kind === "tools" ? <ToolGroupRow key={entry.key} group={entry} sessionId={sessionId} /> : <TimelineItem key={entry.key} item={entry} sessionId={sessionId} />,
				)}
			</div>
		</details>
	);
}

/**
 * Tool calls made back to back, as one row that opens to list them. While one
 * runs, the row names it, so the work still reads as it happens.
 */
function ToolGroupRow({ group, sessionId }: { group: ToolGroup; sessionId: string }) {
	const statuses = group.items.map((item) => item.activity.status);
	const current = [...group.items].reverse().find((item) => item.activity.status === "running" || item.activity.status === "pending");
	const status = current ? "running" : statuses.includes("failed") ? "failed" : "completed";
	return (
		<details className="group/tools text-label text-muted-foreground">
			<summary className="flex cursor-pointer list-none items-center gap-2 rounded-sm outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden">
				<ChevronRight aria-hidden size={14} className="shrink-0 transition-transform group-open/tools:rotate-90 motion-reduce:transition-none" />
				<span className="shrink-0">{group.items.length} tool calls</span>
				{current ? <span className="min-w-0 flex-1 truncate text-passive">{current.activity.summary}</span> : <span className="flex-1" />}
				<ActivityStatus status={status} />
			</summary>
			<div className="mt-2 ml-1.5 flex flex-col gap-2 border-l border-border pl-3">
				{group.items.map((item) => (
					<TimelineItem key={item.key} item={item} sessionId={sessionId} />
				))}
			</div>
		</details>
	);
}

function TimelineItem({ item, sessionId }: { item: Item; sessionId: string }) {
	switch (item.kind) {
		case "message":
			return item.message.role === "user" ? (
				<>
					<MessageImages sessionId={sessionId} message={item.message} />
					{item.message.text.trim() !== "" || !item.message.content?.length ? (
						<div className="max-w-[85%] self-end rounded-lg bg-card px-3 py-2 text-body whitespace-pre-wrap">{item.message.text}</div>
					) : null}
				</>
			) : (
				<ChatMarkdown text={item.message.text} streaming={item.message.streaming} />
			);
		case "turn-end":
			return <TurnEnd turn={item.turn} />;
		case "activity":
			return (
				<div data-activity-id={item.activity.id} className="-mx-1.5 rounded-md px-1.5">
					<ActivityItem activity={item.activity} sessionId={sessionId} />
				</div>
			);
	}
}

function TurnEnd({ turn }: { turn: ConversationTurn }) {
	if (turn.state === "failed") {
		return (
			<div role="alert" className="flex items-start gap-2 text-label text-destructive">
				<CircleAlert aria-hidden size={14} className="mt-0.5 shrink-0" />
				<span className="whitespace-pre-wrap">{turn.errorMessage || "This turn failed."}</span>
			</div>
		);
	}
	return (
		<div className="flex items-center gap-2 text-label text-muted-foreground">
			<Square aria-hidden size={12} className="shrink-0" />
			{turn.failureCode === "DAEMON_RESTARTED" ? "Stopped when the daemon restarted" : turn.state === "interrupted" ? "Stopped" : "Cancelled"}
		</div>
	);
}

const ACTIVITY_ICONS: Record<string, typeof Wrench> = {
	command: SquareTerminal,
	file_change: FilePen,
	reasoning: Brain,
	plan: ListChecks,
	mcp_tool: Wrench,
};

function ActivityStatus({ status }: { status: string }) {
	switch (status) {
		case "running":
		case "pending":
			return <LoaderCircle role="img" aria-label="Running" size={12} className="shrink-0 animate-spin text-status-working motion-reduce:animate-none" />;
		case "completed":
		case "resolved":
			return <Check role="img" aria-label="Done" size={12} className="shrink-0 text-passive" />;
		case "failed":
			return <X role="img" aria-label="Failed" size={12} className="shrink-0 text-destructive" />;
		default:
			return <Ban role="img" aria-label="Cancelled" size={12} className="shrink-0 text-passive" />;
	}
}

function ActivityItem({ activity, sessionId }: { activity: ConversationActivity; sessionId: string }) {
	if (activity.activityKind === "approval") return <ApprovalItem activity={activity} sessionId={sessionId} />;
	if (activity.activityKind === "system") {
		return (
			<div role="note" className="flex items-start gap-2 text-label text-muted-foreground">
				<Info aria-hidden size={14} className="mt-0.5 shrink-0" />
				<span>{activity.summary}</span>
			</div>
		);
	}
	if (activity.activityKind === "plan") return <PlanItem activity={activity} />;
	if (activity.activityKind === "reasoning") return <ReasoningItem activity={activity} />;

	const Icon = ACTIVITY_ICONS[activity.activityKind] ?? Wrench;
	const body = typeof activity.detail?.text === "string" ? activity.detail.text.slice(0, 4000) : "";
	const row = (
		<>
			<Icon aria-hidden size={14} className="shrink-0" />
			<span className="min-w-0 flex-1 truncate">{activity.summary}</span>
			<ActivityStatus status={activity.status} />
		</>
	);
	if (!body) {
		return <div className="flex items-center gap-2 text-label text-muted-foreground">{row}</div>;
	}
	return (
		<details className="group text-label text-muted-foreground">
			<summary className="flex cursor-pointer list-none items-center gap-2 rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden">{row}</summary>
			<pre
				className={cn(
					"mt-1.5 mb-0 ml-5.5 max-h-60 overflow-auto rounded-md bg-card p-2.5 text-caption whitespace-pre-wrap",
					activity.activityKind === "reasoning" ? "font-sans" : "font-mono",
				)}
			>
				{body}
			</pre>
		</details>
	);
}

/** The agent's thinking, shown as it is written rather than behind a disclosure. */
function ReasoningItem({ activity }: { activity: ConversationActivity }) {
	const text = typeof activity.detail?.text === "string" ? activity.detail.text.trim() : "";
	return (
		<div className="flex items-start gap-2 text-label text-muted-foreground">
			<Brain aria-hidden size={14} className={cn("mt-0.5 shrink-0", activity.status === "running" && "text-status-working")} />
			<span className="min-w-0 flex-1 whitespace-pre-wrap">{text || activity.summary}</span>
		</div>
	);
}

function PlanItem({ activity }: { activity: ConversationActivity }) {
	const entries = activity.detail?.entries ?? [];
	return (
		<div className="flex flex-col gap-1.5 text-label">
			<div className="flex items-center gap-2 text-muted-foreground">
				<ListChecks aria-hidden size={14} className="shrink-0" />
				Plan
			</div>
			<ul className="m-0 ml-5.5 flex list-none flex-col gap-1 p-0">
				{entries.map((entry, i) => {
					const Mark = entry.status === "completed" ? CircleCheck : entry.status === "in_progress" ? CircleDot : Circle;
					return (
						<li key={i} className={cn("flex items-start gap-2", entry.status === "completed" && "text-muted-foreground")}>
							<Mark aria-label={entry.status.replace("_", " ")} size={12} className={cn("mt-0.5 shrink-0", entry.status === "in_progress" && "text-status-working")} />
							<span>{entry.content}</span>
						</li>
					);
				})}
			</ul>
		</div>
	);
}

function ApprovalItem({ activity, sessionId }: { activity: ConversationActivity; sessionId: string }) {
	const agentName = useContext(AgentName);
	const questions = approvalQuestions(activity.detail);
	if (questions) return <AgentQuestions activity={activity} questions={questions} sessionId={sessionId} agentName={agentName} />;
	return <PermissionItem activity={activity} sessionId={sessionId} />;
}

function PermissionItem({ activity, sessionId }: { activity: ConversationActivity; sessionId: string }) {
	const agentName = useContext(AgentName);
	const [deciding, setDeciding] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const options = activity.detail?.options ?? [];

	if (activity.status !== "pending") {
		const chosen = options.find((o) => o.id === activity.detail?.decision);
		const allowed = chosen?.kind.startsWith("allow");
		const Icon = allowed ? ShieldCheck : ShieldX;
		const verb = activity.status === "resolved" ? (chosen?.name ?? "Decided") : "No decision (the turn ended)";
		return (
			<div className="flex items-center gap-2 text-label text-muted-foreground">
				<Icon aria-hidden size={14} className="shrink-0" />
				<span className="min-w-0 flex-1 truncate">
					{verb}: {activity.summary}
				</span>
			</div>
		);
	}

	const decide = async (optionId: string) => {
		if (!activity.requestId) return;
		setDeciding(optionId);
		setError(null);
		const res = await api.resolveApproval(sessionId, activity.requestId, optionId);
		if (!res.ok) {
			setError(res.error.message);
			setDeciding(null);
		}
	};

	return (
		<div role="group" aria-label="Permission request" className="flex flex-col gap-2.5 rounded-lg bg-card p-3">
			<div className="flex items-start gap-2 text-body">
				<span aria-hidden className="w-3.5 shrink-0 text-center font-semibold text-status-in-review">
					?
				</span>
				<span>
					{agentName} asks to: <span className="font-medium">{activity.summary}</span>
				</span>
			</div>
			<div className="flex flex-wrap gap-2 pl-5.5">
				{options.map((option, i) => (
					<Button
						key={option.id}
						size="sm"
						variant={i === 0 && option.kind.startsWith("allow") ? "primary" : "secondary"}
						disabled={deciding !== null}
						onClick={() => void decide(option.id)}
					>
						{deciding === option.id ? "…" : option.name}
					</Button>
				))}
			</div>
			{error ? (
				<p role="alert" className="m-0 pl-5.5 text-label text-destructive">
					{error}
				</p>
			) : null}
		</div>
	);
}

function Composer({
	sessionId,
	busy,
	disabledReason,
	placeholder,
	harness,
	plain,
	conversation,
	online,
}: {
	sessionId: string;
	busy: boolean;
	disabledReason: string | null;
	placeholder: string;
	/** The chat's agent: its mark and name in the agent and model picker. */
	harness: string;
	/** A plain chat: no permission or plan mode to pick, no slash commands. */
	plain: boolean;
	conversation: ConversationSnapshot | null;
	online: boolean;
}) {
	const [text, setText] = useState("");
	const [sending, setSending] = useState(false);
	const [stopping, setStopping] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const area = useRef<HTMLTextAreaElement>(null);
	// Pasted or dropped screenshots go with the next message; `adding` counts
	// those still being read.
	const [images, setImages] = useState<ImageAttachment[]>([]);
	const [adding, setAdding] = useState(0);
	const [dragging, setDragging] = useState(false);

	// The settings as the daemon reports them; a pick shows at once, until the
	// next snapshot (or a failure) replaces it.
	const reported = conversation?.settings ?? {};
	const [pending, setPending] = useState<TurnSettings | null>(null);
	const settings = pending ?? reported;
	const reportedKey = JSON.stringify(reported);
	useEffect(() => setPending(null), [reportedKey]);
	const catalog = useModels({ sessionId }, `${conversation?.controller ?? ""}|${reportedKey}`, online);
	const changeSettings = async (change: TurnSettings) => {
		setPending({ ...settings, ...change });
		setError(null);
		const res = await api.setSessionSettings(sessionId, change);
		if (!res.ok) {
			setPending(null);
			setError(res.error.message);
		}
	};

	useLayoutEffect(() => {
		const el = area.current;
		if (!el) return;
		el.style.height = "auto";
		el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
	}, [text]);

	const send = async () => {
		const message = text.trim();
		if ((!message && images.length === 0) || sending || adding > 0 || disabledReason) return;
		setSending(true);
		setError(null);
		const clientMessageId = crypto.randomUUID();
		const attachments = images.map(({ mimeType, data }) => ({ mimeType, data }));
		rememberSentImages(clientMessageId, images);
		const res = await api.sendMessage(sessionId, message, clientMessageId, attachments);
		setSending(false);
		if (res.ok) {
			setText("");
			setImages([]);
		} else setError(res.error.message);
	};

	const addImages = async (files: File[]) => {
		if (files.length === 0) return;
		const { take, dropped } = takeUpTo(images.length + adding, files);
		setError(dropped ? `A message can carry at most ${MAX_IMAGES} images.` : null);
		setAdding((n) => n + take.length);
		for (const file of take) {
			try {
				const image = await toAttachment(file);
				setImages((list) => (list.length < MAX_IMAGES ? [...list, image] : list));
			} catch (err) {
				setError(err instanceof Error ? err.message : "Could not read the image.");
			} finally {
				setAdding((n) => n - 1);
			}
		}
	};
	const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
		const files = pastedImages(e.clipboardData);
		if (files.length === 0) return;
		e.preventDefault();
		void addImages(files);
	};
	const acceptsDrop = (e: DragEvent) => disabledReason === null && Array.from(e.dataTransfer.items).some((i) => i.kind === "file" && i.type.startsWith("image/"));

	const stop = async () => {
		setStopping(true);
		const res = await api.interrupt(sessionId);
		setStopping(false);
		if (!res.ok && res.error.code !== "CHAT_NO_ACTIVE_TURN") setError(res.error.message);
	};

	// A message starting with `/` offers the agent's commands; a busy chat
	// queues the command like any message, so it runs after the turn.
	const slash = useSlashMenu({ text, setText, area, source: { sessionId }, enabled: !plain && online && disabledReason === null });

	const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
		if (slash.onKeyDown(e)) return;
		if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
			e.preventDefault();
			void send();
		}
	};

	return (
		<div className="shrink-0 px-6 py-3">
			<div className="mx-auto flex w-full max-w-[720px] flex-col gap-1.5">
				<div
					className={cn("relative flex flex-col gap-1 rounded-lg bg-card p-2 focus-within:ring-2 focus-within:ring-ring", dragging && "ring-2 ring-ring")}
					onDragOver={(e) => {
						if (!acceptsDrop(e)) return;
						e.preventDefault();
						e.dataTransfer.dropEffect = "copy";
						setDragging(true);
					}}
					onDragLeave={(e) => {
						if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false);
					}}
					onDrop={(e) => {
						setDragging(false);
						if (!acceptsDrop(e)) return;
						e.preventDefault();
						void addImages(droppedImages(e.dataTransfer));
						area.current?.focus();
					}}
				>
					{slash.menu}
					<ComposerImages images={images} disabled={sending} onRemove={(id) => setImages((list) => list.filter((i) => i.id !== id))} />
					<textarea
						ref={area}
						rows={1}
						value={text}
						disabled={disabledReason !== null}
						onChange={(e) => {
							setText(e.target.value);
							slash.noteCaret();
						}}
						{...slash.textareaProps}
						onKeyDown={onKeyDown}
						onPaste={onPaste}
						aria-label="Message"
						placeholder={disabledReason ?? placeholder}
						className="max-h-[200px] min-h-8 resize-none bg-transparent px-1.5 py-1.5 text-body text-foreground outline-none placeholder:text-passive disabled:cursor-not-allowed"
					/>
					<div className="flex h-7 items-center justify-between gap-2">
						{disabledReason === null ? (
							<AgentModelPicker harness={harness || undefined} catalog={catalog} settings={settings} onChange={(change) => void changeSettings(change)} disabled={!online} />
						) : (
							<span />
						)}
						<div className="flex shrink-0 items-center gap-1">
							{disabledReason === null && !plain ? (
								<>
									<PermissionPicker catalog={catalog} settings={settings} onChange={(change) => void changeSettings(change)} disabled={!online} />
									<PlanPill settings={settings} onChange={(change) => void changeSettings(change)} disabled={!online} />
								</>
							) : null}
							<ContextMeter usage={conversation?.usage} />
							{busy ? (
								<Button variant="secondary" size="icon-sm" aria-label="Stop" title="Stop" onClick={() => void stop()} disabled={stopping}>
									<Square className="size-3" />
								</Button>
							) : null}
							<Button
								size="icon-sm"
								aria-label="Send"
								title="Send (Enter)"
								onClick={() => void send()}
								disabled={(!text.trim() && images.length === 0) || sending || adding > 0 || disabledReason !== null}
							>
								{sending ? <LoaderCircle className="animate-spin motion-reduce:animate-none" /> : <ArrowUp />}
							</Button>
						</div>
					</div>
				</div>
				{error ? (
					<p role="alert" className="m-0 text-label text-destructive">
						{error}
					</p>
				) : null}
			</div>
		</div>
	);
}
