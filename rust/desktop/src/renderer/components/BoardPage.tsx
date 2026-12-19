import { useEffect, useMemo, useRef, useState, type DragEvent, type ReactNode } from "react";
import { Folder, LoaderCircle, Play, Trash2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Pressable } from "@/components/ui/pressable";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Select, type SelectOption } from "@/components/ui/select";
import { cn } from "@/lib/utils";
import type { ProjectSummary, SessionView } from "../../shared/bridge";
import { daemonOf } from "../../shared/daemon-ids";
import { api } from "../lib/api";
import { addIdea, changeIdeas, ideaBody, ideaTitle, laneOf, LANES, markStarted, moveIdea, newIdea, removeIdea, updateIdea, useIdeas, type Idea, type Lane } from "../lib/ideas";
import { openNewChat } from "./NewChatDialog";
import { Page } from "./PageLayout";
import { SessionGlyph } from "./SessionStatus";

/** What a drag carries: the idea's id. */
const DRAG_TYPE = "application/x-orc-idea";

/** Where a dragged idea would land: in Ideas in front of `beforeId` (null: at the end), or on Started. */
type DropTarget = { lane: "ideas"; beforeId: string | null } | { lane: "started" };

/** The idea has no project yet: the new-chat dialog asks for one when it starts. */
const NO_PROJECT = "";

/**
 * The idea board, app-wide: write ideas down in Ideas, and drag one to
 * Started (or press its Start button) to start a chat from it. An idea with a
 * project starts at once with the agent's defaults; one without asks for the
 * project in the new-chat dialog, its text already written. The board stays
 * on screen, so ideas can be started one after another.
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
	const waiting = ideas.filter((i) => laneOf(i) === "ideas");
	const started = ideas.filter((i) => laneOf(i) === "started");
	const sessionsById = useMemo(() => new Map(sessions.map((s) => [s.id, s])), [sessions]);
	const [dragId, setDragId] = useState<string | null>(null);
	const [drop, setDrop] = useState<DropTarget | null>(null);
	const [starting, setStarting] = useState<ReadonlySet<string>>(new Set());
	const [errors, setErrors] = useState<ReadonlyMap<string, string>>(new Map());

	const projectName = (id: string | null): string | null => {
		const project = id ? projects.find((p) => p.id === id) : undefined;
		if (!project) return null;
		const where = daemonLabels?.get(daemonOf(project.id));
		return where ? `${project.name} on ${where}` : project.name;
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
		const res = await api.createSession(project.id, idea.text);
		setStarting((current) => {
			const next = new Set(current);
			next.delete(idea.id);
			return next;
		});
		if (res.ok) changeIdeas((list) => markStarted(list, idea.id, project.id, res.data.session.id, new Date().toISOString()));
		else setError(idea.id, res.error.message);
	};

	const endDrag = () => {
		setDragId(null);
		setDrop(null);
	};
	const dragged = (e: DragEvent): Idea | undefined => {
		const id = e.dataTransfer.getData(DRAG_TYPE) || dragId;
		return waiting.find((i) => i.id === id);
	};
	/** Lets the lane take the drag; only ideas still waiting move. */
	const accept = (e: DragEvent, target: DropTarget) => {
		if (!dragId || !e.dataTransfer.types.includes(DRAG_TYPE)) return;
		e.preventDefault();
		e.dataTransfer.dropEffect = "move";
		setDrop((current) => (sameTarget(current, target) ? current : target));
	};
	const leave = (e: DragEvent<HTMLElement>) => {
		if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDrop(null);
	};

	const dropOnIdeas = (e: DragEvent) => {
		e.preventDefault();
		const idea = dragged(e);
		const target = drop;
		endDrag();
		if (idea && target?.lane === "ideas") changeIdeas((list) => moveIdea(list, idea.id, target.beforeId));
	};
	const dropOnStarted = (e: DragEvent) => {
		e.preventDefault();
		const idea = dragged(e);
		endDrag();
		if (idea) void start(idea);
	};

	const dropLine = <div aria-hidden className="-my-[5px] h-0.5 shrink-0 rounded-full bg-ring" />;

	return (
		<Page title="Board" fill>
			<div className="grid min-h-0 flex-1 grid-cols-2 divide-x divide-border">
				<LaneColumn
					lane="ideas"
					count={waiting.length}
					targeted={false}
					onDragOver={(e) => accept(e, { lane: "ideas", beforeId: null })}
					onDragLeave={leave}
					onDrop={dropOnIdeas}
				>
					<IdeaComposer projectOptions={projectOptions} />
					{waiting.length === 0 ? <p className="m-0 px-1 text-caption text-passive">Ideas you write down wait here until you start them.</p> : null}
					{waiting.map((idea, index) => (
						<div key={idea.id} className="contents">
							{drop?.lane === "ideas" && drop.beforeId === idea.id && dragId !== idea.id ? dropLine : null}
							<IdeaCard
								idea={idea}
								projectName={projectName(idea.projectId)}
								projectOptions={projectOptions}
								starting={starting.has(idea.id)}
								error={errors.get(idea.id) ?? null}
								dragging={dragId === idea.id}
								onStart={() => void start(idea)}
								onDragStart={(e) => {
									e.dataTransfer.setData(DRAG_TYPE, idea.id);
									e.dataTransfer.effectAllowed = "move";
									setDragId(idea.id);
								}}
								onDragEnd={endDrag}
								onDragOver={(e) => {
									// The upper half drops in front of this card, the lower half after it.
									const box = e.currentTarget.getBoundingClientRect();
									const before = e.clientY < box.top + box.height / 2 ? idea.id : (waiting[index + 1]?.id ?? null);
									accept(e, { lane: "ideas", beforeId: before });
									e.stopPropagation();
								}}
							/>
						</div>
					))}
					{drop?.lane === "ideas" && drop.beforeId === null && dragId !== waiting.at(-1)?.id ? dropLine : null}
				</LaneColumn>

				<LaneColumn
					lane="started"
					count={started.length}
					targeted={drop?.lane === "started"}
					onDragOver={(e) => accept(e, { lane: "started" })}
					onDragLeave={leave}
					onDrop={dropOnStarted}
				>
					{drop?.lane === "started" ? (
						<div className="flex h-16 shrink-0 items-center justify-center rounded-lg border border-border-strong text-label text-muted-foreground">Drop to start a chat</div>
					) : started.length === 0 ? (
						<p className="m-0 px-1 text-caption text-passive">Drag an idea here, or press its Start button, to start a chat with it.</p>
					) : null}
					{started.map((idea) => (
						<StartedCard
							key={idea.id}
							idea={idea}
							session={idea.sessionId ? sessionsById.get(idea.sessionId) : undefined}
							projectName={projectName(idea.projectId)}
							onOpen={() => idea.projectId && idea.sessionId && onOpenSession(idea.projectId, idea.sessionId)}
							onRemove={() => changeIdeas((list) => removeIdea(list, idea.id))}
						/>
					))}
				</LaneColumn>
			</div>
		</Page>
	);
}

function sameTarget(a: DropTarget | null, b: DropTarget): boolean {
	if (!a || a.lane !== b.lane) return false;
	return a.lane === "started" || (b.lane === "ideas" && a.beforeId === b.beforeId);
}

/** One lane: a compact header (dot, name, count) over its cards; lanes share the dividers between them. */
function LaneColumn({
	lane,
	count,
	targeted,
	onDragOver,
	onDragLeave,
	onDrop,
	children,
}: {
	lane: Lane;
	count: number;
	/** A dragged idea is over it. */
	targeted: boolean;
	onDragOver: (e: DragEvent<HTMLElement>) => void;
	onDragLeave: (e: DragEvent<HTMLElement>) => void;
	onDrop: (e: DragEvent<HTMLElement>) => void;
	children: ReactNode;
}) {
	const name = LANES.find((l) => l.id === lane)?.name ?? lane;
	return (
		<section
			aria-label={name}
			onDragOver={onDragOver}
			onDragLeave={onDragLeave}
			onDrop={onDrop}
			className={cn("flex min-h-0 min-w-0 flex-col", targeted && "bg-interactive-hover")}
		>
			<header className="flex h-9 shrink-0 items-center gap-2 px-4">
				<span aria-hidden className={cn("size-2 shrink-0 rounded-full", lane === "started" ? "bg-status-working" : "bg-status-idle")} />
				<h2 className="m-0 text-control font-medium">{name}</h2>
				<span className="text-caption text-muted-foreground tabular-nums">{count}</span>
			</header>
			<ScrollArea className="min-h-0 flex-1">
				<div className="flex flex-col gap-2 px-3 pb-3">{children}</div>
			</ScrollArea>
		</section>
	);
}

/** Writes a new idea down: Enter adds it, Shift+Enter starts a new line. The project is optional and stays chosen for the next one. */
function IdeaComposer({ projectOptions }: { projectOptions: SelectOption[] }) {
	const [text, setText] = useState("");
	const [projectId, setProjectId] = useState(NO_PROJECT);
	// A project that went away is no longer offered.
	const chosen = projectOptions.some((o) => o.value === projectId) ? projectId : NO_PROJECT;
	const add = () => {
		if (!text.trim()) return;
		changeIdeas((list) => addIdea(list, newIdea(text, chosen || null)));
		setText("");
	};
	return (
		<div className="flex flex-col gap-2 rounded-lg bg-card p-2 focus-within:ring-2 focus-within:ring-ring">
			<textarea
				rows={2}
				value={text}
				onChange={(e) => setText(e.target.value)}
				onKeyDown={(e) => {
					if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
						e.preventDefault();
						add();
					}
				}}
				aria-label="New idea"
				placeholder="Write down an idea…"
				className="resize-none bg-transparent px-1.5 py-1 text-body text-foreground outline-none placeholder:text-passive"
			/>
			<div className="flex h-7 items-center justify-between gap-2">
				<Select label="Project" value={chosen} options={projectOptions} onValueChange={setProjectId} />
				<Button size="sm" onClick={add} disabled={!text.trim()}>
					Add idea
				</Button>
			</div>
		</div>
	);
}

const CARD = "group/card relative flex shrink-0 flex-col rounded-lg border border-border bg-card";

/** An idea waiting to start: drag it, start it, or press it to edit. */
function IdeaCard({
	idea,
	projectName,
	projectOptions,
	starting,
	error,
	dragging,
	onStart,
	onDragStart,
	onDragEnd,
	onDragOver,
}: {
	idea: Idea;
	projectName: string | null;
	projectOptions: SelectOption[];
	starting: boolean;
	error: string | null;
	dragging: boolean;
	onStart: () => void;
	onDragStart: (e: DragEvent<HTMLElement>) => void;
	onDragEnd: () => void;
	onDragOver: (e: DragEvent<HTMLElement>) => void;
}) {
	const [editing, setEditing] = useState(false);
	if (editing) return <IdeaEditor idea={idea} projectOptions={projectOptions} onDone={() => setEditing(false)} />;
	const title = ideaTitle(idea.text);
	const body = ideaBody(idea.text);
	return (
		<div
			draggable={!starting}
			onDragStart={onDragStart}
			onDragEnd={onDragEnd}
			onDragOver={onDragOver}
			className={cn(CARD, "cursor-grab hover:bg-interactive-hover active:cursor-grabbing", dragging && "opacity-50")}
		>
			<Pressable
				aria-label={`Edit idea: ${title}`}
				title="Edit"
				disabled={starting}
				onClick={() => setEditing(true)}
				className="flex flex-col gap-1 rounded-lg px-3 py-2.5 focus-visible:ring-inset"
			>
				<span className="line-clamp-2 pr-14 text-control font-medium text-foreground">{title}</span>
				{body ? <span className="line-clamp-3 text-label whitespace-pre-line text-muted-foreground">{body}</span> : null}
				<span className="mt-1 flex min-w-0 items-center gap-1.5 text-caption text-passive">
					{starting ? (
						<>
							<LoaderCircle aria-hidden size={12} className="shrink-0 animate-spin motion-reduce:animate-none" />
							Starting the chat…
						</>
					) : (
						<>
							<Folder aria-hidden size={12} className="shrink-0" />
							<span className="truncate">{projectName ?? "No project yet"}</span>
						</>
					)}
				</span>
			</Pressable>
			{error ? (
				<p role="alert" className="m-0 px-3 pb-2.5 text-label text-destructive">
					{error}
				</p>
			) : null}
			{!starting ? (
				// One action slot, shown under the pointer or keyboard focus.
				<div className="absolute top-1.5 right-1.5 flex items-center opacity-0 group-hover/card:opacity-100 group-has-[:focus-visible]/card:opacity-100">
					<Button variant="quiet" size="icon-xs" aria-label={`Start a chat: ${title}`} title={projectName ? `Start a chat in ${projectName}` : "Start a chat"} onClick={onStart}>
						<Play />
					</Button>
					<Button variant="destructive-ghost" size="icon-xs" aria-label={`Delete idea: ${title}`} title="Delete idea" onClick={() => changeIdeas((list) => removeIdea(list, idea.id))}>
						<Trash2 />
					</Button>
				</div>
			) : null}
		</div>
	);
}

/** Edits an idea in place: Enter saves, Escape cancels. */
function IdeaEditor({ idea, projectOptions, onDone }: { idea: Idea; projectOptions: SelectOption[]; onDone: () => void }) {
	const [text, setText] = useState(idea.text);
	const [projectId, setProjectId] = useState(idea.projectId ?? NO_PROJECT);
	const area = useRef<HTMLTextAreaElement>(null);
	useEffect(() => {
		const el = area.current;
		if (!el) return;
		el.focus();
		el.setSelectionRange(el.value.length, el.value.length);
	}, []);
	const save = () => {
		if (!text.trim()) return;
		changeIdeas((list) => updateIdea(list, idea.id, { text: text.trim(), projectId: projectId || null }));
		onDone();
	};
	return (
		<div className="flex shrink-0 flex-col gap-2 rounded-lg bg-card p-2 ring-2 ring-ring">
			<textarea
				ref={area}
				rows={3}
				value={text}
				onChange={(e) => setText(e.target.value)}
				onKeyDown={(e) => {
					if (e.key === "Escape") {
						e.preventDefault();
						onDone();
					} else if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
						e.preventDefault();
						save();
					}
				}}
				aria-label="Idea"
				className="resize-none bg-transparent px-1.5 py-1 text-body text-foreground outline-none"
			/>
			<div className="flex h-7 items-center justify-between gap-2">
				<Select label="Project" value={projectOptions.some((o) => o.value === projectId) ? projectId : NO_PROJECT} options={projectOptions} onValueChange={setProjectId} />
				<div className="flex shrink-0 items-center gap-1">
					<Button variant="ghost" size="sm" onClick={onDone}>
						Cancel
					</Button>
					<Button size="sm" onClick={save} disabled={!text.trim()}>
						Save
					</Button>
				</div>
			</div>
		</div>
	);
}

/** An idea whose chat has started: press it to open the chat. */
function StartedCard({
	idea,
	session,
	projectName,
	onOpen,
	onRemove,
}: {
	idea: Idea;
	session: SessionView | undefined;
	projectName: string | null;
	onOpen: () => void;
	onRemove: () => void;
}) {
	const title = ideaTitle(idea.text);
	return (
		<div className={cn(CARD, "hover:bg-interactive-hover")}>
			<Pressable aria-label={`Open chat: ${title}`} onClick={onOpen} className="flex flex-col gap-1 rounded-lg px-3 py-2.5 focus-visible:ring-inset">
				<span className="line-clamp-2 pr-8 text-control font-medium text-foreground">{title}</span>
				<span className="mt-1 flex min-w-0 items-center gap-1.5 text-caption text-muted-foreground">
					{session ? (
						<>
							<SessionGlyph session={session} />
							<span className="shrink-0">{session.displayStatus}</span>
						</>
					) : (
						<span className="shrink-0 text-passive">Chat not loaded</span>
					)}
					{projectName ? <span className="truncate text-passive">· {projectName}</span> : null}
				</span>
			</Pressable>
			<div className="absolute top-1.5 right-1.5 flex items-center opacity-0 group-hover/card:opacity-100 group-has-[:focus-visible]/card:opacity-100">
				<Button variant="quiet" size="icon-xs" aria-label={`Remove from board: ${title}`} title="Remove from board (the chat stays)" onClick={onRemove}>
					<X />
				</Button>
			</div>
		</div>
	);
}
