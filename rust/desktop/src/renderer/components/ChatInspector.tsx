import { useEffect, useId, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { Circle, CircleCheck, CircleDot, FilePen, FolderOpen, GitCompare, LayoutList, LoaderCircle, PanelRight, PanelRightClose, ShieldQuestion, SquareTerminal, Wrench, Flag } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { ConversationSnapshot, GitCommit, SessionView } from "../../shared/bridge";
import { getBridge } from "../bridge";
import { contextReading, formatTokens } from "../lib/composer-settings";
import { buildInspector, feedTime, formatDuration, type ChangedFile, type ChatStatusTone, type FeedEvent, type FeedTone, type TurnSummary } from "../lib/inspector";
import { INSPECTOR_MAX_WIDTH, INSPECTOR_MIN_WIDTH, type InspectorSection, type RailTab } from "../lib/inspector-prefs";
import { shortcutLabel } from "../lib/shortcuts";
import { ChangeCounts, StatusMark } from "./ChangeMarks";
import { ChangesPanel } from "./ChangesPanel";
import { Empty, Section } from "./RailSection";
import { FilePath } from "./FilePath";
import { ShowAllFiles } from "./TurnFiles";
import { peekOverlayClass, type PeekOverlay } from "./EdgePeek";
import { isRemote } from "../hooks";
import { LOCAL_DAEMON } from "../../shared/daemon-ids";

/** Changed files the rail lists before "Show all"; the rest open in place. */
export const RAIL_FILES_SHOWN = 5;

/** The rail's views, as the icon buttons at the left of its header. */
const RAIL_TABS: { id: RailTab; label: string; icon: typeof Wrench }[] = [
	{ id: "overview", label: "Overview", icon: LayoutList },
	{ id: "changes", label: "Changes", icon: GitCompare },
];

/**
 * The chat's right rail (after the main app's session inspector). Overview:
 * what the agent is doing, its plan, the files it changed, a feed of its tool
 * calls and permission requests, and where it works; clicking a feed row
 * scrolls the chat to that step. Changes: what git says (see ChangesPanel).
 */

const STATUS_DOT: Record<ChatStatusTone, string> = {
	working: "bg-status-working animate-pulse motion-reduce:animate-none",
	waiting: "bg-status-in-review",
	starting: "bg-status-working",
	idle: "bg-passive",
	asleep: "border border-passive",
	ended: "border border-passive",
};

const FEED_DOT: Record<FeedTone, string> = {
	now: "bg-status-working animate-pulse motion-reduce:animate-none",
	good: "bg-success",
	warn: "bg-status-in-review",
	bad: "bg-destructive",
	neutral: "bg-passive",
};

const FEED_ICON: Record<FeedEvent["kind"], typeof Wrench> = {
	command: SquareTerminal,
	file_change: FilePen,
	mcp_tool: Wrench,
	approval: ShieldQuestion,
	turn: Flag,
};

export function ChatInspector({
	session,
	conversation,
	width,
	onResize,
	onResizeEnd,
	onJump,
	onOpenFile,
	onOpenUncommitted,
	onOpenCommit,
	gitKey,
	onClose,
	tab,
	onSelectTab,
	sections,
	onToggleSection,
	peek,
	onPin,
}: {
	/** Set while the rail is hidden: it overlays the chat and slides in from the edge (see EdgePeek). */
	peek?: PeekOverlay;
	/** While peeking: keep the rail open. */
	onPin: () => void;
	session: SessionView;
	conversation: ConversationSnapshot | null;
	width: number;
	onResize: (width: number) => void;
	/** A resize ended: store the width. */
	onResizeEnd: () => void;
	onJump: (activityId: string) => void;
	/** A "Files changed" row: open that file's diff across the chat. */
	onOpenFile: (path: string) => void;
	/** A row of the Changes view: open that file's uncommitted diff. */
	onOpenUncommitted: (path: string) => void;
	/** A commit of the Changes view: open its diff. */
	onOpenCommit: (commit: GitCommit) => void;
	/** Changes when the agent may have changed the worktree: git is asked again. */
	gitKey: string;
	onClose: () => void;
	/** The view this chat shows. */
	tab: RailTab;
	onSelectTab: (tab: RailTab) => void;
	/** Which sections this chat left open. */
	sections: Record<InspectorSection, boolean>;
	onToggleSection: (section: InspectorSection) => void;
}) {
	return (
		<aside
			ref={peek?.ref}
			aria-label="Chat details"
			style={{ width }}
			inert={peek ? !peek.shown : undefined}
			className={cn("flex max-w-[45%] shrink-0 flex-col border-l border-border bg-background", peek ? peekOverlayClass("right", peek.shown) : "relative")}
		>
			<ResizeHandle width={width} onResize={onResize} onResizeEnd={onResizeEnd} />
			<div className="flex h-9 shrink-0 items-center justify-between border-b border-border px-2">
				<div role="group" aria-label="Details views" className="flex items-center gap-1">
					{RAIL_TABS.map(({ id, label, icon: Icon }) => (
						<Button key={id} variant="quiet" size="icon-sm" aria-label={label} aria-pressed={tab === id} title={label} onClick={() => onSelectTab(id)}>
							<Icon />
						</Button>
					))}
				</div>
				{/* While peeking, the button keeps the rail open. */}
				{peek ? (
					<Button variant="quiet" size="icon-sm" aria-label="Show details" aria-expanded={false} title={`Show details (${shortcutLabel("details")})`} onClick={onPin}>
						<PanelRight />
					</Button>
				) : (
					<Button variant="quiet" size="icon-sm" aria-label="Hide details" aria-expanded title={`Hide details (${shortcutLabel("details")})`} onClick={onClose}>
						<PanelRightClose />
					</Button>
				)}
			</div>
			{/* Keyed, so each view starts at its own top. */}
			<div key={tab} className="min-h-0 flex-1 overflow-y-auto py-2">
				{tab === "changes" ? (
					<ChangesPanel key={session.id} session={session} active={!peek || peek.shown} refreshKey={gitKey} sections={sections} onToggleSection={onToggleSection} onOpenFile={onOpenUncommitted} onOpenCommit={onOpenCommit} />
				) : (
					<Overview session={session} conversation={conversation} sections={sections} onToggleSection={onToggleSection} onJump={onJump} onOpenFile={onOpenFile} />
				)}
			</div>
		</aside>
	);
}

function Overview({
	session,
	conversation,
	sections,
	onToggleSection,
	onJump,
	onOpenFile,
}: {
	session: SessionView;
	conversation: ConversationSnapshot | null;
	sections: Record<InspectorSection, boolean>;
	onToggleSection: (section: InspectorSection) => void;
	onJump: (activityId: string) => void;
	onOpenFile: (path: string) => void;
}) {
	const model = buildInspector(session, conversation);
	const reading = contextReading(conversation?.usage);
	const folder = session.workspacePath ?? session.workspace?.path;
	const folderGone = session.isTerminated && session.workspace?.state === "removed";

	return (
		<>
			<Section title="Status" open={sections.status} onToggle={() => onToggleSection("status")}>
				<div className="flex flex-col gap-1.5 px-1.5">
					<div className="flex items-center gap-2 text-body">
						<span aria-hidden className={cn("inline-block size-2 shrink-0 rounded-full", STATUS_DOT[model.status.tone])} />
						<span className="font-medium">{model.status.label}</span>
					</div>
					{model.status.hint ? <p className="m-0 text-label text-muted-foreground">{model.status.hint}</p> : null}
					{model.turn ? <TurnLine turn={model.turn} /> : <p className="m-0 text-label text-muted-foreground">No turns yet.</p>}
					<dl className="m-0 mt-1 grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-label">
						<Fact label="Turns" value={String(model.turnCount)} />
						<Fact label="Commands" value={String(model.commands)} />
						<Fact label="Files changed" value={String(model.files.length)} />
						{reading && conversation?.usage ? (
							<Fact
								label="Context"
								value={`${reading.percent}% (${formatTokens(conversation.usage.contextUsed)} of ${formatTokens(conversation.usage.contextWindow)})`}
								className={reading.severity === "critical" ? "text-status-exited" : reading.severity === "warn" ? "text-status-in-review" : undefined}
							/>
						) : null}
					</dl>
				</div>
			</Section>

			{model.plan ? (
				<Section title="Plan" meta={`${model.plan.done}/${model.plan.total}`} open={sections.plan} onToggle={() => onToggleSection("plan")}>
					<ul className="m-0 flex list-none flex-col gap-1 px-1.5 text-label">
						{model.plan.entries.map((entry, i) => {
							const Mark = entry.status === "completed" ? CircleCheck : entry.status === "in_progress" ? CircleDot : Circle;
							return (
								<li key={i} className={cn("flex items-start gap-2", entry.status === "completed" && "text-muted-foreground line-through decoration-passive")}>
									<Mark aria-label={entry.status.replace("_", " ")} size={12} className={cn("mt-0.5 shrink-0", entry.status === "in_progress" && "text-status-working")} />
									<span className="min-w-0">{entry.content}</span>
								</li>
							);
						})}
					</ul>
				</Section>
			) : null}

			<Section title="Files changed" meta={model.files.length ? String(model.files.length) : undefined} open={sections.files} onToggle={() => onToggleSection("files")}>
				{model.files.length === 0 ? (
					<Empty>No edits yet.</Empty>
				) : (
					<RailFiles key={session.id} files={model.files} onOpenFile={onOpenFile} />
				)}
			</Section>

			<Section title="Activity" meta={model.feedTotal > model.feed.length ? `${model.feed.length} of ${model.feedTotal}` : model.feed.length ? String(model.feed.length) : undefined} open={sections.activity} onToggle={() => onToggleSection("activity")}>
				{model.feed.length === 0 ? (
					<Empty>Commands, edits and permission requests show up here.</Empty>
				) : (
					<ul className="m-0 flex list-none flex-col p-0">
						{model.feed.map((event) => (
							<FeedRow key={event.key} event={event} onJump={onJump} />
						))}
					</ul>
				)}
			</Section>

			<Section title="Workspace" open={sections.workspace} onToggle={() => onToggleSection("workspace")}>
				<dl className="m-0 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-4 gap-y-1 px-1.5 text-label">
					{session.branch ? <Fact label="Branch" value={session.branch} mono /> : null}
					{session.workspace?.base ? <Fact label="Based on" value={`${session.workspace.base.ref} @ ${session.workspace.base.sha.slice(0, 8)}`} mono /> : null}
					{folder ? <Fact label="Folder" value={folder} mono /> : null}
					{session.workspace?.note && session.workspace.state !== "preparing" ? <Fact label="Note" value={session.workspace.note} /> : null}
					{conversation?.settings?.model ? <Fact label="Model" value={conversation.settings.model} mono /> : null}
					<Fact label="Started" value={feedTime(session.createdAt)} />
				</dl>
				{folder && !folderGone && !isRemote(session.id) ? <OpenFolder folder={folder} /> : null}
			</Section>
		</>
	);
}

/**
 * The chat's changed files, newest first: the first {@link RAIL_FILES_SHOWN},
 * and the rest behind "Show all". Clicking one opens its diff across the chat.
 */
function RailFiles({ files, onOpenFile }: { files: ChangedFile[]; onOpenFile: (path: string) => void }) {
	const [expanded, setExpanded] = useState(false);
	const listId = useId();
	const shown = expanded ? files : files.slice(0, RAIL_FILES_SHOWN);
	return (
		<div className="flex flex-col">
			<ul id={listId} className="m-0 flex list-none flex-col p-0">
				{shown.map((file) => (
					<li key={file.path} title={`${file.path}: show the diff`}>
						<button
							type="button"
							onClick={() => onOpenFile(file.path)}
							className="flex h-7 w-full items-center gap-2 rounded-md px-1.5 text-left text-label outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring"
						>
							{file.running ? (
								<span className="flex w-3.5 shrink-0 justify-center">
									<LoaderCircle aria-label="Editing" size={12} className="animate-spin text-status-working motion-reduce:animate-none" />
								</span>
							) : (
								<StatusMark status={file.status} />
							)}
							<FilePath path={file.path} />
							{file.additions || file.deletions ? (
								<ChangeCounts additions={file.additions} deletions={file.deletions} />
							) : file.edits > 1 ? (
								<span className="shrink-0 font-mono text-caption tabular-nums text-passive">×{file.edits}</span>
							) : null}
						</button>
					</li>
				))}
			</ul>
			{files.length > RAIL_FILES_SHOWN ? (
				<ShowAllFiles total={files.length} expanded={expanded} listId={listId} onToggle={() => setExpanded((open) => !open)} />
			) : null}
		</div>
	);
}

function Fact({ label, value, mono = false, className }: { label: string; value: string; mono?: boolean; className?: string }) {
	return (
		<>
			<dt className="text-muted-foreground">{label}</dt>
			<dd className={cn("m-0 min-w-0 truncate", mono && "font-mono text-caption leading-[inherit]", className)} title={value}>
				{value}
			</dd>
		</>
	);
}

/**
 * A long folder is cut at its start first; the file name is cut at its end
 * only once the folder is gone, so the row never overflows the rail.
 */
function TurnLine({ turn }: { turn: TurnSummary }) {
	const now = useNow(turn.running);
	const end = turn.completedAt ? Date.parse(turn.completedAt) : now;
	const took = Number.isNaN(Date.parse(turn.startedAt)) ? null : formatDuration(end - Date.parse(turn.startedAt));
	const tools = `${turn.tools} tool call${turn.tools === 1 ? "" : "s"}`;
	const text = turn.running
		? `This turn: ${took ?? "running"}, ${tools}`
		: `Last turn ${turn.state === "completed" ? "finished" : turn.state}${took ? ` in ${took}` : ""}, ${tools}`;
	return <p className="m-0 text-label text-muted-foreground tabular-nums">{text}</p>;
}

/** The current time, ticking each second while `live`. */
function useNow(live: boolean): number {
	const [now, setNow] = useState(() => Date.now());
	useEffect(() => {
		if (!live) return;
		setNow(Date.now());
		const timer = window.setInterval(() => setNow(Date.now()), 1000);
		return () => window.clearInterval(timer);
	}, [live]);
	return now;
}

function FeedRow({ event, onJump }: { event: FeedEvent; onJump: (activityId: string) => void }) {
	const Icon = FEED_ICON[event.kind];
	const body = (
		<>
			<span aria-hidden className={cn("size-1.5 shrink-0 rounded-full", FEED_DOT[event.tone])} />
			<Icon aria-hidden size={12} className="shrink-0 text-muted-foreground" />
			<span className="min-w-0 flex-1 truncate">{event.label}</span>
			<span className="shrink-0 font-mono text-caption tabular-nums text-passive">{feedTime(event.at)}</span>
		</>
	);
	const rowClass = "flex h-7 w-full items-center gap-2 rounded-md px-1.5 text-left text-label";
	const activityId = event.activityId;
	return (
		<li title={event.label}>
			{activityId ? (
				<button
					type="button"
					onClick={() => onJump(activityId)}
					className={cn(rowClass, "outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring")}
				>
					{body}
				</button>
			) : (
				<div className={cn(rowClass, "text-muted-foreground")}>{body}</div>
			)}
		</li>
	);
}

/** Only for this computer's chats: a server's folder is on its disk, not this one. */
function OpenFolder({ folder }: { folder: string }) {
	const [error, setError] = useState<string | null>(null);
	const open = async () => {
		setError(null);
		const res = await getBridge().openPath(LOCAL_DAEMON, folder);
		if (!res.ok) setError(res.message ?? "Could not open the folder.");
	};
	return (
		<div className="mt-2 flex flex-col items-start gap-1 px-1.5">
			<Button variant="secondary" size="sm" onClick={() => void open()}>
				<FolderOpen />
				Open folder
			</Button>
			{error ? (
				<p role="alert" className="m-0 text-label text-destructive">
					{error}
				</p>
			) : null}
		</div>
	);
}

/** Drag the rail's left edge to resize it; arrow keys do the same from the keyboard. */
export function ResizeHandle({ width, onResize, onResizeEnd, label = "Resize details" }: { label?: string; width: number; onResize: (width: number) => void; onResizeEnd: () => void }) {
	const drag = useRef<{ x: number; width: number } | null>(null);
	const clamp = (w: number) => Math.round(Math.min(INSPECTOR_MAX_WIDTH, Math.max(INSPECTOR_MIN_WIDTH, w)));
	const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
		if (e.button !== 0) return;
		e.currentTarget.setPointerCapture(e.pointerId);
		drag.current = { x: e.clientX, width };
	};
	// The width is stored once, when the drag ends, not on every move.
	const endDrag = () => {
		if (!drag.current) return;
		drag.current = null;
		onResizeEnd();
	};
	return (
		<div
			role="separator"
			aria-orientation="vertical"
			aria-label={label}
			aria-valuemin={INSPECTOR_MIN_WIDTH}
			aria-valuemax={INSPECTOR_MAX_WIDTH}
			aria-valuenow={width}
			tabIndex={0}
			onPointerDown={onPointerDown}
			onPointerMove={(e) => {
				if (drag.current) onResize(clamp(drag.current.width + drag.current.x - e.clientX));
			}}
			onPointerUp={endDrag}
			onPointerCancel={endDrag}
			onKeyDown={(e) => {
				if (e.key === "ArrowLeft") onResize(clamp(width + 16));
				else if (e.key === "ArrowRight") onResize(clamp(width - 16));
				else return;
				e.preventDefault();
				onResizeEnd();
			}}
			className="group absolute inset-y-0 -left-1 z-10 w-2 cursor-col-resize outline-none"
		>
			<span className="pointer-events-none absolute inset-y-0 left-[3px] w-0.5 bg-ring opacity-0 transition-opacity duration-150 group-hover:opacity-60 group-focus-visible:opacity-100" />
		</div>
	);
}
