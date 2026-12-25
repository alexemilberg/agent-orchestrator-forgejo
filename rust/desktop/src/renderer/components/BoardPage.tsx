import { useId, useMemo, useState, type DragEvent, type KeyboardEvent, type ReactNode } from "react";
import { ArchiveArrowUp, Ban, ChevronDown, CircleCheck, CirclePlay, Folder, Lightbulb, LoaderCircle, Play, Plus, RotateCcw, Trash2, Undo2, type LucideIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Pressable } from "@/components/ui/pressable";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Select, type SelectOption } from "@/components/ui/select";
import { cn } from "@/lib/utils";
import type { ProjectSummary, SessionView } from "../../shared/bridge";
import { daemonOf } from "../../shared/daemon-ids";
import { api, type StartSettings } from "../lib/api";
import { boardLanes, canDrop, type BoardCard } from "../lib/board";
import { readWontDoOpen, saveWontDoOpen } from "../lib/board-view";
import { defaultSettingsFor, readChatDefaults } from "../lib/chat-defaults";
import { startSettings } from "../lib/composer-settings";
import { endsAtLabel } from "../lib/ended-chats";
import {
	addIdea,
	changeIdeas,
	closeIdea,
	ideaBody,
	ideaTitle,
	joinIdea,
	LANES,
	markStarted,
	moveIdea,
	newIdea,
	removeIdea,
	reopenIdea,
	updateIdea,
	useIdeas,
	type Closed,
	type Idea,
	type Lane,
} from "../lib/ideas";
import { archiveChat, setChatFinished, unarchiveChat } from "./EndChat";
import { HostIcon } from "./HostIcon";
import { openNewChat } from "./NewChatDialog";
import { Page } from "./PageLayout";
import { SessionGlyph, sessionTitle, statusText } from "./SessionStatus";

/**
 * What a chat started from an idea sends: the default conversation mode
 * (Settings → Chats), fitted to Claude Code's modes on the project's daemon.
 * Without them (the read failed or was slow) it starts without the default,
 * as the new-chat composer does, rather than in a mode the agent may refuse.
 */
async function defaultStart(projectId: string): Promise<StartSettings> {
	const settings = await defaultSettingsFor(readChatDefaults(), async () => {
		const res = await api.getAgentModels(daemonOf(projectId), "claude-code");
		return res.ok ? res.data.permissionModes : null;
	});
	return startSettings(settings);
}

/** What a drag carries: the card's key. */
const DRAG_TYPE = "application/x-orc-card";

/** Where a dragged card would land: in Ideas in front of `beforeId` (an idea id; null: at the end), or on another lane. */
type DropTarget = { lane: "ideas"; beforeId: string | null } | { lane: Exclude<Lane, "ideas"> };

/** The idea has no project yet: the new-chat dialog asks for one when it starts. */
const NO_PROJECT = "";

/** The handlers that make a card draggable. */
interface DragHandlers {
	draggable: boolean;
	onDragStart: (e: DragEvent<HTMLElement>) => void;
	onDragEnd: () => void;
}

/** A card's title: the idea's when it came from one, else the chat's. */
function cardTitle(card: BoardCard): string {
	if (card.kind === "idea") return ideaTitle(card.idea.text);
	return card.idea ? ideaTitle(card.idea.text) : sessionTitle(card.session);
}

/**
 * The board, app-wide: every idea and every chat. Ideas wait in Ideas until
 * one is dragged to Started (or its Start button pressed), which starts a
 * chat from it: at once with the agent's defaults when it has a project,
 * through the new-chat dialog when not. Every chat shows in the lane its
 * state says: open in Started, marked done or ended in Done, archived in
 * Won't do. Moving a chat's card does what the chat's own buttons do: Done
 * marks it done (it ends 12 hours later), Won't do archives it, Started takes
 * either back. Ideas never started can be set aside in Done or Won't do too.
 */
export function BoardPage({
	projects,
	sessions,
	daemonLabels,
	onOpenSession,
}: {
	projects: ProjectSummary[];
	sessions: SessionView[];
	daemonLabels?: ReadonlyMap<string, string>;
	onOpenSession: (projectId: string, sessionId: string) => void;
}) {
	const ideas = useIdeas();
	const lanes = useMemo(() => boardLanes(ideas, sessions), [ideas, sessions]);
	const waiting = lanes.ideas;
	const [wontDoOpen, setWontDoOpen] = useState(readWontDoOpen);
	const [dragKey, setDragKey] = useState<string | null>(null);
	const [drop, setDrop] = useState<DropTarget | null>(null);
	const [starting, setStarting] = useState<ReadonlySet<string>>(new Set());
	const [errors, setErrors] = useState<ReadonlyMap<string, string>>(new Map());
	// The idea dialog stays mounted while it closes, so it can animate out; each opening starts fresh.
	const [dialog, setDialog] = useState<DialogState | null>(null);
	const [dialogOpen, setDialogOpen] = useState(false);
	const [dialogSeq, setDialogSeq] = useState(0);
	const openDialog = (state: DialogState) => {
		setDialog(state);
		setDialogSeq((n) => n + 1);
		setDialogOpen(true);
	};
	const allCards = useMemo(() => Object.values(lanes).flat(), [lanes]);
	const dragged = dragKey ? allCards.find((c) => c.key === dragKey) : undefined;

	const projectName = (id: string | null | undefined): string | null => {
		const project = id ? projects.find((p) => p.id === id) : undefined;
		if (!project) return null;
		const where = daemonLabels?.get(daemonOf(project.id));
		return where ? `${project.name} on ${where}` : project.name;
	};
	/** A chat card's project: its name, and with several hosts an icon for the one the chat is on. */
	const chatPlace = (id: string): ReactNode => {
		const project = projects.find((p) => p.id === id);
		if (!project) return null;
		const host = daemonLabels?.get(daemonOf(id));
		return (
			<>
				<span className="truncate">{project.name}</span>
				{host ? <HostIcon id={id} name={host} /> : null}
			</>
		);
	};
	const projectOptions: SelectOption[] = useMemo(
		() => [
			{ value: NO_PROJECT, label: "No project" },
			...projects.map((p) => {
				const where = daemonLabels?.get(daemonOf(p.id));
				return { value: p.id, label: where ? `${p.name} on ${where}` : p.name };
			}),
		],
		[projects, daemonLabels],
	);

	const setError = (id: string, message: string | null) =>
		setErrors((current) => {
			const next = new Map(current);
			if (message) next.set(id, message);
			else next.delete(id);
			return next;
		});

	const start = async (idea: Idea) => {
		if (starting.has(idea.id)) return;
		setError(idea.id, null);
		const project = idea.projectId ? projects.find((p) => p.id === idea.projectId && !p.folderMissing) : undefined;
		if (!project) {
			// No project yet (or it is gone): the new-chat dialog asks, with the idea already written.
			openNewChat({
				projectId: idea.projectId ?? undefined,
				prompt: idea.text,
				onStarted: (projectId, sessionId) => changeIdeas((list) => markStarted(list, idea.id, projectId, sessionId, new Date().toISOString())),
			});
			return;
		}
		setStarting((current) => new Set(current).add(idea.id));
		const res = await api.createSession(project.id, idea.text, await defaultStart(project.id));
		setStarting((current) => {
			const next = new Set(current);
			next.delete(idea.id);
			return next;
		});
		if (res.ok) changeIdeas((list) => markStarted(list, idea.id, project.id, res.data.session.id, new Date().toISOString()));
		else setError(idea.id, res.error.message);
	};
	const close = (idea: Idea, as: Closed) => changeIdeas((list) => closeIdea(list, idea.id, as, new Date().toISOString()));
	const reopen = (idea: Idea) => changeIdeas((list) => reopenIdea(list, idea.id));
	const remove = (idea: Idea) => changeIdeas((list) => removeIdea(list, idea.id));
	const openChat = (s: SessionView) => onOpenSession(s.projectId, s.id);
	/** Back to Started: takes back Done and unarchives, whichever is set (older chats can have both). */
	const reopenChat = async (s: SessionView) => {
		if (s.endsAt) await setChatFinished(s, false);
		if (s.doneAt) await unarchiveChat(s);
	};

	/** Moves a card to a lane, doing what that means for it. */
	const moveTo = (card: BoardCard, lane: Lane, beforeId: string | null = null) => {
		if (!canDrop(card, lane)) return;
		if (card.kind === "idea") {
			const idea = card.idea;
			if (lane === "ideas") changeIdeas((list) => moveIdea(reopenIdea(list, idea.id), idea.id, beforeId));
			else if (lane === "started") void start(idea);
			else close(idea, lane);
			return;
		}
		const s = card.session;
		if (lane === "done") void setChatFinished(s, true);
		else if (lane === "wont_do") archiveChat(s);
		else void reopenChat(s);
	};

	const endDrag = () => {
		setDragKey(null);
		setDrop(null);
	};
	const dragHandlers = (card: BoardCard): DragHandlers => ({
		draggable: (card.kind === "idea" && !card.idea.sessionId && !starting.has(card.idea.id)) || (card.kind === "chat" && !card.session.isTerminated),
		onDragStart: (e) => {
			e.dataTransfer.setData(DRAG_TYPE, card.key);
			e.dataTransfer.effectAllowed = "move";
			setDragKey(card.key);
		},
		onDragEnd: endDrag,
	});
	/** Lets the lane take the drag when the card may go there. */
	const accept = (e: DragEvent, target: DropTarget) => {
		if (!dragged || !e.dataTransfer.types.includes(DRAG_TYPE) || !canDrop(dragged, target.lane)) return;
		e.preventDefault();
		e.dataTransfer.dropEffect = "move";
		setDrop((current) => (sameTarget(current, target) ? current : target));
	};
	const leave = (e: DragEvent<HTMLElement>) => {
		if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDrop(null);
	};
	const dropOn = (lane: Lane) => (e: DragEvent) => {
		e.preventDefault();
		const card = dragged;
		const target = drop;
		endDrag();
		if (card) moveTo(card, lane, target?.lane === "ideas" ? target.beforeId : null);
	};
	const laneDrop = (lane: Exclude<Lane, "ideas">) => ({
		targeted: drop?.lane === lane,
		onDragOver: (e: DragEvent<HTMLElement>) => accept(e, { lane }),
		onDragLeave: leave,
		onDrop: dropOn(lane),
	});

	const dropLine = <div aria-hidden className="-my-[5px] h-0.5 shrink-0 rounded-full bg-ring" />;
	const dropHint = (text: string) => (
		<div className="flex h-14 shrink-0 items-center justify-center rounded-lg border border-dashed border-ring text-label text-muted-foreground">{text}</div>
	);
	const isChat = dragged?.kind === "chat";
	const empty = (text: string) => <p className="m-0 px-6 py-8 text-center text-label text-muted-foreground">{text}</p>;

	/** Started: open chats, and ideas whose chat is not loaded. */
	const startedCard = (card: BoardCard) =>
		card.kind === "chat" ? (
			<ChatCard
				key={card.key}
				title={cardTitle(card)}
				session={card.session}
				place={chatPlace(card.session.projectId)}
				dragging={dragKey === card.key}
				drag={dragHandlers(card)}
				onOpen={() => openChat(card.session)}
				onDone={() => void setChatFinished(card.session, true)}
			/>
		) : (
			<ChatCard key={card.key} title={cardTitle(card)} place={projectName(card.idea.projectId)} dragging={false} drag={dragHandlers(card)} />
		);
	/** Done and Won't do. */
	const closedCard = (card: BoardCard) => {
		const title = cardTitle(card);
		if (card.kind === "idea") {
			const idea = card.idea;
			return (
				<ClosedCard
					key={card.key}
					title={title}
					struck={idea.closed === "wont_do"}
					place={projectName(idea.projectId)}
					dragging={dragKey === card.key}
					drag={dragHandlers(card)}
					onOpen={() => (idea.sessionId ? undefined : openDialog({ mode: "edit", idea }))}
					actions={
						idea.sessionId ? null : (
							<>
								<Button variant="quiet" size="icon-xs" aria-label={`Reopen: ${title}`} title="Reopen (back to Ideas)" onClick={() => reopen(idea)}>
									<RotateCcw />
								</Button>
								<Button variant="destructive-ghost" size="icon-xs" aria-label={`Delete: ${title}`} title="Delete from the board" onClick={() => remove(idea)}>
									<Trash2 />
								</Button>
							</>
						)
					}
				/>
			);
		}
		const s = card.session;
		const place = chatPlace(s.projectId);
		const state = s.isTerminated ? "Ended" : s.endsAt ? `Ends ${endsAtLabel(s.endsAt)}` : "Archived";
		return (
			<ClosedCard
				key={card.key}
				title={title}
				struck={false}
				status={state}
				place={place}
				dragging={dragKey === card.key}
				drag={dragHandlers(card)}
				onOpen={() => openChat(s)}
				actions={
					s.isTerminated ? null : s.endsAt ? (
						<Button variant="quiet" size="icon-xs" aria-label={`Undo done: ${title}`} title="Undo done (back to Started)" onClick={() => void reopenChat(s)}>
							<Undo2 />
						</Button>
					) : (
						<Button variant="quiet" size="icon-xs" aria-label={`Unarchive: ${title}`} title="Unarchive (back to Started)" onClick={() => void reopenChat(s)}>
							<ArchiveArrowUp />
						</Button>
					)
				}
			/>
		);
	};

	return (
		<Page title="Board" fill>
			{/* Three equal columns that fill the page up to a readable card width; it scrolls sideways when narrow. */}
			<div className="flex min-h-0 flex-1 overflow-x-auto">
				<div className="grid min-h-0 flex-1 grid-cols-[repeat(3,minmax(280px,480px))] gap-2.5 p-2.5">
					<LaneColumn
						lane="ideas"
						count={waiting.length}
						targeted={false}
						action={
							<Button variant="quiet" size="icon-xs" aria-label="New idea" title="New idea" onClick={() => openDialog({ mode: "new" })}>
								<Plus />
							</Button>
						}
						onDragOver={(e) => accept(e, { lane: "ideas", beforeId: null })}
						onDragLeave={leave}
						onDrop={dropOn("ideas")}
					>
						{waiting.length === 0 ? empty("No ideas yet. Press + to write one down.") : null}
						{waiting.map((card, index) => {
							if (card.kind !== "idea") return null;
							const idea = card.idea;
							return (
								<div key={card.key} className="contents">
									{drop?.lane === "ideas" && drop.beforeId === idea.id && dragKey !== card.key ? dropLine : null}
									<IdeaCard
										idea={idea}
										projectName={projectName(idea.projectId)}
										onEdit={() => openDialog({ mode: "edit", idea })}
										starting={starting.has(idea.id)}
										error={errors.get(idea.id) ?? null}
										dragging={dragKey === card.key}
										drag={dragHandlers(card)}
										onStart={() => void start(idea)}
										onWontDo={() => close(idea, "wont_do")}
										onDragOver={(e) => {
											// The upper half drops in front of this card, the lower half after it.
											const box = e.currentTarget.getBoundingClientRect();
											const next = waiting[index + 1];
											const before = e.clientY < box.top + box.height / 2 ? idea.id : next?.kind === "idea" ? next.idea.id : null;
											accept(e, { lane: "ideas", beforeId: before });
											e.stopPropagation();
										}}
									/>
								</div>
							);
						})}
						{drop?.lane === "ideas" && drop.beforeId === null && dragKey !== waiting.at(-1)?.key ? dropLine : null}
					</LaneColumn>

					<LaneColumn lane="started" count={lanes.started.length} {...laneDrop("started")}>
						{drop?.lane === "started"
							? dropHint(isChat ? "Drop to reopen" : "Drop to start a chat")
							: lanes.started.length === 0
								? empty("No open chats. Drag an idea here, or press its Start button, to start one.")
								: null}
						{lanes.started.map(startedCard)}
					</LaneColumn>

					{/* One column: Done, with Won't do folded to its header at the bottom until opened. */}
					<div className="flex min-h-0 min-w-0 flex-col gap-2.5">
						<LaneColumn lane="done" count={lanes.done.length} {...laneDrop("done")}>
							{drop?.lane === "done" ? dropHint(isChat ? "Drop to mark done (ends in 12 h)" : "Drop to mark done") : lanes.done.length === 0 ? empty("Nothing done yet.") : null}
							{lanes.done.map(closedCard)}
						</LaneColumn>
						<LaneColumn
							lane="wont_do"
							count={lanes.wont_do.length}
							fold={{
								open: wontDoOpen,
								hint: isChat ? "Drop to archive" : "Drop to set aside",
								onToggle: () => {
									setWontDoOpen(!wontDoOpen);
									saveWontDoOpen(!wontDoOpen);
								},
							}}
							{...laneDrop("wont_do")}
						>
							{drop?.lane === "wont_do"
								? dropHint(isChat ? "Drop to archive (keeps the worktree)" : "Drop to set aside")
								: lanes.wont_do.length === 0
									? empty("Ideas you drop and chats you archive land here.")
									: null}
							{lanes.wont_do.map(closedCard)}
						</LaneColumn>
					</div>
				</div>
			</div>
			{dialog ? <IdeaDialog key={dialogSeq} state={dialog} open={dialogOpen} projectOptions={projectOptions} onClose={() => setDialogOpen(false)} /> : null}
		</Page>
	);
}

type DialogState = { mode: "new" } | { mode: "edit"; idea: Idea };

/** The project a new idea starts with: the one picked for the last new idea. */
let lastProjectId: string = NO_PROJECT;

function sameTarget(a: DropTarget | null, b: DropTarget): boolean {
	if (!a || a.lane !== b.lane) return false;
	return a.lane !== "ideas" || (b.lane === "ideas" && a.beforeId === b.beforeId);
}

const LANE_ICON: Record<Lane, LucideIcon> = { ideas: Lightbulb, started: CirclePlay, done: CircleCheck, wont_do: Ban };

const LANE_TONE: Record<Lane, string> = {
	ideas: "text-status-in-review",
	started: "text-status-working",
	done: "text-status-ready",
	wont_do: "text-muted-foreground",
};

/** One lane: a sunken tray with a header (icon, name, count) over its cards. With `fold` the header opens and closes it, and still takes drops while closed. */
function LaneColumn({
	lane,
	count,
	targeted,
	action,
	fold,
	onDragOver,
	onDragLeave,
	onDrop,
	children,
}: {
	lane: Lane;
	count: number;
	/** A dragged card is over it and may land here. */
	targeted: boolean;
	/** A button at the header's end (Ideas: New idea). */
	action?: ReactNode;
	/** The lane can be folded down to its header; `hint` says what a drop on the closed header does. */
	fold?: { open: boolean; hint: string; onToggle: () => void };
	onDragOver: (e: DragEvent<HTMLElement>) => void;
	onDragLeave: (e: DragEvent<HTMLElement>) => void;
	onDrop: (e: DragEvent<HTMLElement>) => void;
	children: ReactNode;
}) {
	const name = LANES.find((l) => l.id === lane)?.name ?? lane;
	const Icon = LANE_ICON[lane];
	const closed = fold !== undefined && !fold.open;
	const listId = useId();
	const label = (
		<>
			<Icon aria-hidden size={14} className={cn("shrink-0", LANE_TONE[lane])} />
			<span className="truncate text-control font-semibold">{name}</span>
			<span className="text-label font-normal text-muted-foreground tabular-nums">{count}</span>
		</>
	);
	return (
		<section
			aria-label={name}
			onDragOver={onDragOver}
			onDragLeave={onDragLeave}
			onDrop={onDrop}
			className={cn(
				"flex min-h-0 min-w-0 basis-11 flex-col overflow-hidden rounded-lg bg-sidebar transition-[flex-grow] duration-panel ease-drawer motion-reduce:transition-none",
				closed ? "shrink-0 grow-0" : "grow",
				targeted && "bg-interactive-active",
				targeted && closed && "ring-1 ring-ring ring-inset",
			)}
		>
			<header className="flex h-11 shrink-0 items-center gap-2 pr-2">
				<h2 className="m-0 flex min-w-0 flex-1 self-stretch">
					{fold ? (
						<Pressable
							aria-expanded={fold.open}
							aria-controls={listId}
							onClick={fold.onToggle}
							className="flex min-w-0 flex-1 items-center gap-2 rounded-lg pr-1.5 pl-3.5 focus-visible:ring-inset"
						>
							{label}
							<span className="ml-auto truncate text-label font-normal text-muted-foreground">{targeted && closed ? fold.hint : null}</span>
							<ChevronDown
								aria-hidden
								size={14}
								className={cn("shrink-0 text-muted-foreground transition-transform duration-panel ease-drawer motion-reduce:transition-none", closed && "rotate-180")}
							/>
						</Pressable>
					) : (
						<span className="flex min-w-0 flex-1 items-center gap-2 pl-3.5">{label}</span>
					)}
				</h2>
				{action}
			</header>
			<ScrollArea id={listId} inert={closed} className="min-h-0 flex-1">
				<div className="flex flex-col gap-2 px-2 pb-2">{children}</div>
			</ScrollArea>
		</section>
	);
}

/**
 * Writes a new idea down, or edits one: a title, an optional description and
 * an optional project. Enter in the title or Ctrl+Enter (Cmd+Enter) anywhere
 * saves. The title and description together are the chat's first message.
 */
function IdeaDialog({ state, open, projectOptions, onClose }: { state: DialogState; open: boolean; projectOptions: SelectOption[]; onClose: () => void }) {
	const editing = state.mode === "edit" ? state.idea : null;
	const [title, setTitle] = useState(editing ? ideaTitle(editing.text) : "");
	const [body, setBody] = useState(editing ? ideaBody(editing.text) : "");
	const [projectId, setProjectId] = useState(editing ? (editing.projectId ?? NO_PROJECT) : lastProjectId);
	const titleId = useId();
	const bodyId = useId();
	// A project that went away is no longer offered.
	const chosen = projectOptions.some((o) => o.value === projectId) ? projectId : NO_PROJECT;
	const ready = title.trim() !== "";

	const save = () => {
		if (!ready) return;
		const text = joinIdea(title, body);
		if (editing) changeIdeas((list) => updateIdea(list, editing.id, { text, projectId: chosen || null }));
		else {
			lastProjectId = chosen;
			changeIdeas((list) => addIdea(list, newIdea(text, chosen || null)));
		}
		onClose();
	};
	const submitKey = (e: KeyboardEvent, plainEnter: boolean) => {
		if (e.key !== "Enter" || e.nativeEvent.isComposing || e.shiftKey) return;
		if (!plainEnter && !(e.ctrlKey || e.metaKey)) return;
		e.preventDefault();
		save();
	};

	return (
		<Dialog open={open} onOpenChange={(next) => !next && onClose()}>
			<DialogContent className="max-w-lg" showCloseButton={false}>
				<DialogHeader>
					<DialogTitle className="text-subtitle">{editing ? "Edit idea" : "New idea"}</DialogTitle>
					<DialogDescription className="sr-only">
						A title, an optional description and project. Starting the idea sends them as the chat's first message.
					</DialogDescription>
				</DialogHeader>
				<div className="flex flex-col gap-1.5">
					<label htmlFor={titleId} className="text-control font-medium text-foreground">
						Title
					</label>
					<Input id={titleId} autoFocus value={title} onChange={(e) => setTitle(e.target.value)} onKeyDown={(e) => submitKey(e, true)} placeholder="What should be done?" />
				</div>
				<div className="flex flex-col gap-1.5">
					<label htmlFor={bodyId} className="text-control font-medium text-foreground">
						Description <span className="font-normal text-muted-foreground">(optional)</span>
					</label>
					<textarea
						id={bodyId}
						rows={6}
						value={body}
						onChange={(e) => setBody(e.target.value)}
						onKeyDown={(e) => submitKey(e, false)}
						placeholder="Details, links, acceptance criteria…"
						className="min-h-24 w-full resize-y rounded-(--radius-control) border border-transparent bg-input/50 px-3 py-2 text-sm text-foreground outline-none placeholder:text-muted-foreground focus-visible:bg-interactive-hover"
					/>
				</div>
				<div className="flex items-center justify-between gap-3">
					<span className="text-control font-medium text-foreground">Project</span>
					<Select label="Project" value={chosen} options={projectOptions} onValueChange={setProjectId} />
				</div>
				<DialogFooter className="flex-row items-center">
					{editing ? (
						<Button
							variant="destructive-ghost"
							size="sm"
							onClick={() => {
								changeIdeas((list) => removeIdea(list, editing.id));
								onClose();
							}}
						>
							<Trash2 />
							Delete
						</Button>
					) : null}
					<div className="ml-auto flex items-center gap-2">
						<DialogClose asChild>
							<Button variant="secondary" size="sm">
								Cancel
							</Button>
						</DialogClose>
						<Button size="sm" onClick={save} disabled={!ready}>
							{editing ? "Save" : "Add idea"}
						</Button>
					</div>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}

const DRAGGABLE = "cursor-grab active:cursor-grabbing";
/** The card's action slot, shown under the pointer or keyboard focus. */
const ACTIONS = "absolute top-1.5 right-1.5 flex items-center opacity-0 group-hover/card:opacity-100 group-has-[:focus-visible]/card:opacity-100";

/** The frame every card shares: its title and optional body, one line of facts, an error, and the action slot. */
function CardFrame({
	label,
	title,
	titleClassName,
	body,
	status,
	place,
	error,
	dragging,
	drag,
	disabled,
	onOpen,
	onDragOver,
	actions,
}: {
	/** The card's accessible name. */
	label: string;
	title: string;
	titleClassName?: string;
	body?: string;
	/** Its state: a glyph and words. */
	status?: ReactNode;
	/** Its project and, with several hosts, where it runs. */
	place?: ReactNode;
	error?: string | null;
	dragging: boolean;
	drag: DragHandlers;
	disabled?: boolean;
	onOpen?: () => void;
	onDragOver?: (e: DragEvent<HTMLElement>) => void;
	actions?: ReactNode;
}) {
	const where = place ? (
		<span className="flex min-w-0 items-center gap-1.5">
			<Folder aria-hidden size={12} className="shrink-0" />
			{typeof place === "string" ? <span className="truncate">{place}</span> : place}
		</span>
	) : null;
	const state = status ? <span className="flex shrink-0 items-center gap-1.5">{status}</span> : null;
	const heading = <span className={cn("line-clamp-2 text-control leading-snug font-medium text-foreground", titleClassName)}>{title}</span>;
	const text = body ? <span className="line-clamp-2 text-label leading-snug whitespace-pre-line text-muted-foreground">{body}</span> : null;
	return (
		<div
			{...drag}
			onDragOver={onDragOver}
			className={cn("group/card relative flex shrink-0 flex-col rounded-md bg-card hover:bg-raised", drag.draggable && DRAGGABLE, dragging && "opacity-50")}
		>
			<Pressable
				aria-label={label}
				disabled={disabled}
				onClick={onOpen}
				className="flex flex-col gap-1.5 rounded-[inherit] p-3 focus-visible:ring-inset disabled:opacity-100"
			>
				{heading}
				{text}
				{where || state ? (
					<span className="mt-1 flex min-w-0 items-center justify-between gap-3 text-label text-muted-foreground">
						{where}
						{state}
					</span>
				) : null}
			</Pressable>
			{error ? (
				<p role="alert" className="m-0 px-3 pb-2.5 text-label text-destructive">
					{error}
				</p>
			) : null}
			{actions ? <div className={cn(ACTIONS, "rounded-md bg-raised")}>{actions}</div> : null}
		</div>
	);
}

/** An idea waiting to start: drag it, start it, set it aside, or press it to edit. */
function IdeaCard({
	idea,
	projectName,
	onEdit,
	starting,
	error,
	dragging,
	drag,
	onStart,
	onWontDo,
	onDragOver,
}: {
	idea: Idea;
	projectName: string | null;
	onEdit: () => void;
	starting: boolean;
	error: string | null;
	dragging: boolean;
	drag: DragHandlers;
	onStart: () => void;
	onWontDo: () => void;
	onDragOver: (e: DragEvent<HTMLElement>) => void;
}) {
	const title = ideaTitle(idea.text);
	return (
		<CardFrame
			label={`Edit idea: ${title}`}
			title={title}
			body={ideaBody(idea.text)}
			status={
				starting ? (
					<>
						<LoaderCircle aria-hidden size={12} className="shrink-0 animate-spin motion-reduce:animate-none" />
						Starting the chat…
					</>
				) : null
			}
			place={projectName ?? "No project yet"}
			error={error}
			dragging={dragging}
			drag={drag}
			disabled={starting}
			onOpen={onEdit}
			onDragOver={onDragOver}
			actions={
				starting ? null : (
					<>
						<Button variant="quiet" size="icon-xs" aria-label={`Start a chat: ${title}`} title={projectName ? `Start a chat in ${projectName}` : "Start a chat"} onClick={onStart}>
							<Play />
						</Button>
						<Button variant="quiet" size="icon-xs" aria-label={`Won't do: ${title}`} title="Won't do" onClick={onWontDo}>
							<Ban />
						</Button>
					</>
				)
			}
		/>
	);
}

/** An open chat: press it to open the chat; Done marks it done. Without `session`, an idea whose chat is not loaded. */
function ChatCard({
	title,
	session,
	place,
	dragging,
	drag,
	onOpen,
	onDone,
}: {
	title: string;
	session?: SessionView;
	place: ReactNode;
	dragging: boolean;
	drag: DragHandlers;
	onOpen?: () => void;
	onDone?: () => void;
}) {
	return (
		<CardFrame
			label={`Open chat: ${title}`}
			title={title}
			status={
				session ? (
					<>
						<SessionGlyph session={session} />
						{statusText(session)}
					</>
				) : (
					"Chat not loaded"
				)
			}
			place={place}
			dragging={dragging}
			drag={drag}
			disabled={!onOpen}
			onOpen={onOpen}
			actions={
				onDone ? (
					<Button variant="quiet" size="icon-xs" aria-label={`Mark done: ${title}`} title="Done (ends the chat and removes the worktree in 12 hours)" onClick={onDone}>
						<CircleCheck />
					</Button>
				) : null
			}
		/>
	);
}

/** A card in Done or Won't do: muted; press it to open its chat (or edit an idea that never started). */
function ClosedCard({
	title,
	struck,
	status,
	place,
	dragging,
	drag,
	onOpen,
	actions,
}: {
	title: string;
	/** Won't do ideas are struck through. */
	struck: boolean;
	status?: string;
	place: ReactNode;
	dragging: boolean;
	drag: DragHandlers;
	onOpen: () => void;
	actions: ReactNode;
}) {
	return (
		<CardFrame
			label={title}
			title={title}
			titleClassName={cn("font-normal text-muted-foreground", struck && "line-through decoration-passive")}
			status={status}
			place={place}
			dragging={dragging}
			drag={drag}
			onOpen={onOpen}
			actions={actions}
		/>
	);
}
