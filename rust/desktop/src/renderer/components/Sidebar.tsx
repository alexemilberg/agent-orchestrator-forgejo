import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import {
	Bot,
	CalendarClock,
	ChevronRight,
	Code2,
	Folder,
	FolderPlus,
	FolderTree,
	FolderX,
	ListIcon,
	LoaderCircle,
	MessageSquarePlus,
	MessagesSquare,
	Plus,
	Settings,
	SquareKanban,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Pressable } from "@/components/ui/pressable";
import { ScrollArea } from "@/components/ui/scroll-area";
import { cn } from "@/lib/utils";
import type { DaemonInfo, ProjectSummary, SessionView } from "../../shared/bridge";
import { daemonOf, LOCAL_DAEMON, qualify } from "../../shared/daemon-ids";
import { daemonsLabel, overallState, StatusGlyph, statusLabel } from "./DaemonPanel";
import { SessionGlyph, sessionTitle, statusText } from "./SessionStatus";
import { sessionRowTint } from "../lib/session-tint";
import { HostIcon } from "./HostIcon";
import { SidebarToggle } from "./SidebarToggle";
import { ChatContextMenu } from "./ChatContextMenu";
import { ChatRowActions, RecentChats } from "./SidebarRecent";
import { recentChats, setSidebarLayout, useSidebarLayout } from "../lib/recent-chats";
import { setAppMode, type AppMode } from "../lib/app-mode";
import { UpdateControl } from "./UpdateControl";
import { openNewChat } from "./NewChatDialog";
import { AppearanceMenu } from "./AppearanceMenu";
import { openSettings } from "./SettingsDialog";
import { settingsShortcutLabel } from "../lib/shortcuts";
import { UsageMeters } from "./UsageMeters";
import { useClaudeUsage, type DaemonProjects, type Daemons } from "../hooks";
import { sidebarChats } from "../lib/ended-chats";
import { laneOf, useIdeas } from "../lib/ideas";
import { peekOverlayClass, type PeekOverlay } from "./EdgePeek";

export function Sidebar({
	daemons,
	projects,
	projectsByDaemon,
	loading,
	selectedId,
	activeProjectId,
	sessions,
	unseenChats,
	selectedSessionId,
	adding,
	onHome,
	boardSelected,
	onBoard,
	schedulesSelected,
	scheduleCount,
	onSchedules,
	onSelect,
	onSelectSession,
	onAdd,
	mode,
	bots,
	onNewPlainChat,
	peek,
}: {
	/** What bots mode lists (see BotsSidebar). */
	bots: ReactNode;
	/** Set while the sidebar is hidden: it overlays the page and slides in from the edge (see EdgePeek). */
	peek?: PeekOverlay;
	/** Coding chats in projects, plain chats, or bots (which list themselves); `sessions` holds only this mode's chats. */
	mode: AppMode;
	/** Chat mode: opens the page that starts a plain chat. */
	onNewPlainChat: () => void;
	daemons: Daemons;
	/** Every ready daemon's projects, ids qualified. */
	projects: ProjectSummary[];
	projectsByDaemon: ReadonlyMap<string, DaemonProjects>;
	loading: boolean;
	selectedId: string | null;
	/** The project of the page on screen (its own page or one of its chats); it opens when it changes. */
	activeProjectId: string | null;
	/** This mode's chats (every project's, or the plain ones), the one with the latest message first. Ended and done ones are hidden but for the one on screen. */
	sessions: SessionView[];
	/** Chats whose turn ended while they were not open (see useUnseenChats). */
	unseenChats: ReadonlySet<string>;
	selectedSessionId: string | null;
	adding: boolean;
	onHome: () => void;
	/** The idea board is on screen. */
	boardSelected: boolean;
	onBoard: () => void;
	/** The Schedules page is on screen. */
	schedulesSelected: boolean;
	/** Schedules that are on, on every daemon. */
	scheduleCount: number;
	onSchedules: () => void;
	onSelect: (id: string) => void;
	onSelectSession: (projectId: string, id: string) => void;
	onAdd: () => void;
}) {
	const readyDaemons = (daemons ?? []).filter((d) => d.state.phase === "ready");
	const ready = readyDaemons.length > 0;
	// Claude's limits on the first daemon that is up: this computer's when it runs.
	const usage = useClaudeUsage(readyDaemons[0]?.id ?? null);
	const { expanded, toggle, expand, keepOnly } = useExpandedProjects();
	const waitingIdeas = useIdeas().filter((i) => laneOf(i) === "ideas").length;
	// Once a daemon's list has loaded, drop its removed projects from the remembered set.
	// Not before, and not for a daemon that is down: an empty list then would forget its projects.
	// Joined so the effect runs when the ids change, not on every new array (ids never contain "|").
	const settled = [...projectsByDaemon].filter(([, list]) => !list.loading && list.error === null).map(([id]) => id).join("|");
	const projectIds = projects.map((p) => p.id).join("|");
	useEffect(() => {
		const done = new Set(settled ? settled.split("|") : []);
		if (done.size > 0) keepOnly(projectIds ? projectIds.split("|") : [], (id) => done.has(daemonOf(id)));
	}, [settled, projectIds, keepOnly]);
	// With several daemons, projects sit under the daemon they are on.
	const groups: { daemon: DaemonInfo | null; projects: ProjectSummary[] }[] =
		daemons && daemons.length > 1 ? daemons.map((d) => ({ daemon: d, projects: projects.filter((p) => daemonOf(p.id) === d.id) })) : [{ daemon: null, projects }];
	const [width, setWidth, saveWidth] = useSidebarWidth();
	const layout = useSidebarLayout();
	const flat = layout === "recent";
	const chatMode = mode === "chat";

	useEffect(() => {
		if (activeProjectId) expand(activeProjectId);
	}, [activeProjectId, expand]);
	const sessionsByProject = useMemo(() => {
		const byProject = new Map<string, SessionView[]>();
		for (const s of sessions) byProject.set(s.projectId, [...(byProject.get(s.projectId) ?? []), s]);
		return byProject;
	}, [sessions]);
	const shownByProject = useMemo(() => {
		const shown = new Map<string, SessionView[]>();
		for (const [id, chats] of sessionsByProject) shown.set(id, sidebarChats(chats, selectedSessionId));
		return shown;
	}, [sessionsByProject, selectedSessionId]);
	const renderProject = (project: ProjectSummary) => {
		const selected = project.id === selectedId;
		const open = expanded.has(project.id);
		const chats = shownByProject.get(project.id) ?? [];
		const hasHidden = (sessionsByProject.get(project.id)?.length ?? 0) > chats.length;
		const Icon = project.folderMissing ? FolderX : Folder;
		return (
			<li key={project.id}>
				<div
					className={cn(
						"group/project flex h-8 items-center rounded-md text-control text-muted-foreground",
						"hover:bg-interactive-hover hover:text-foreground",
						selected && "bg-interactive-active text-foreground hover:bg-interactive-active",
					)}
				>
					{/* The folder turns into a chevron under the pointer; it shows or hides the project's chats. */}
					<button
						type="button"
						aria-expanded={open}
						aria-label={`${open ? "Hide" : "Show"} chats in ${project.name}`}
						title={open ? "Hide chats" : "Show chats"}
						onClick={() => toggle(project.id)}
						className="grid size-7 shrink-0 place-items-center rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring"
					>
						<Icon
							aria-hidden
							size={14}
							className={cn("col-start-1 row-start-1 group-hover/project:opacity-0 group-has-[:focus-visible]/project:opacity-0", project.folderMissing && "text-passive")}
						/>
						<ChevronRight
							aria-hidden
							size={14}
							className={cn(
								"col-start-1 row-start-1 text-muted-foreground opacity-0 transition-[rotate] duration-150 ease-out group-hover/project:opacity-100 group-has-[:focus-visible]/project:opacity-100 motion-reduce:transition-none",
								open && "rotate-90",
							)}
						/>
					</button>
					<button
						type="button"
						aria-current={selected ? "page" : undefined}
						title={project.folderMissing ? `${project.path} (folder missing)` : project.path}
						onClick={() => {
							expand(project.id);
							onSelect(project.id);
						}}
						className="flex h-full min-w-0 flex-1 items-center rounded-md pr-1.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
					>
						<span className="truncate">{project.name}</span>
						{project.folderMissing ? <span className="sr-only">(folder missing)</span> : null}
					</button>
				</div>
				{open ? (
					chats.length > 0 ? (
						<ul aria-label={`Chats in ${project.name}`} className="m-0 flex list-none flex-col gap-[5px] py-1">
							{chats.map((s) => {
								const current = s.id === selectedSessionId;
								const title = sessionTitle(s);
								const tint = current ? undefined : sessionRowTint(s, unseenChats.has(s.id));
								return (
									<ChatContextMenu key={s.id} session={s}>
										<li className="group/chat relative">
											<button
												type="button"
												aria-current={current ? "page" : undefined}
												title={`${title} (${statusText(s)})`}
												onClick={() => onSelectSession(project.id, s.id)}
												className={cn(
													"flex h-8 w-full items-center gap-2 rounded-md pr-1.5 pl-7 text-left text-label text-muted-foreground outline-none",
													"hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring group-hover/chat:text-foreground",
													!s.isTerminated && "group-hover/chat:pr-14 group-has-[:focus-visible]/chat:pr-14",
													current
														? "bg-interactive-active text-foreground hover:bg-interactive-active group-hover/chat:bg-interactive-active"
														: (tint?.row ?? "hover:bg-interactive-hover group-hover/chat:bg-interactive-hover"),
												)}
											>
												{/* On a coloured row the glyph takes the text colour; its own would vanish into the fill. */}
												<SessionGlyph session={s} className={tint ? "text-current" : undefined} />
												<span className="truncate">{title}</span>
											</button>
											{!s.isTerminated ? <ChatRowActions session={s} title={title} tint={tint} /> : null}
										</li>
									</ChatContextMenu>
								);
							})}
						</ul>
					) : (
						<p className="m-0 flex h-7 items-center pl-7 text-caption text-passive">{hasHidden ? "No open chats" : "No chats yet"}</p>
					)
				) : null}
			</li>
		);
	};

	// Both modes have Schedules: each lists its own (the count is this mode's).
	const schedulesLink = (
		<Pressable
			aria-current={schedulesSelected ? "page" : undefined}
			onClick={onSchedules}
			className={cn(
				"flex h-8 w-full items-center gap-[7px] rounded-md pr-2.5 pl-[7px] text-control text-muted-foreground",
				"hover:bg-interactive-hover hover:text-foreground",
				schedulesSelected && "bg-interactive-active text-foreground hover:bg-interactive-active",
			)}
		>
			<CalendarClock aria-hidden size={14} className="shrink-0" />
			<span className="min-w-0 flex-1 truncate">Schedules</span>
			{scheduleCount > 0 ? (
				<span className="text-caption text-passive tabular-nums" aria-label={`${scheduleCount} ${scheduleCount === 1 ? "schedule" : "schedules"} on`}>
					{scheduleCount}
				</span>
			) : null}
		</Pressable>
	);

	return (
		<aside
			ref={peek?.ref}
			style={{ width }}
			inert={peek ? !peek.shown : undefined}
			className={cn(
				"flex max-w-[45%] shrink-0 flex-col border-r border-border bg-sidebar text-sidebar-foreground",
				peek ? peekOverlayClass("left", peek.shown) : "relative",
			)}
		>
			<SidebarResizeHandle width={width} onResize={(next) => setWidth(next, false)} onResizeEnd={saveWidth} />
			{/* The toggle leads the row, so it sits where the page header's show button does when the sidebar is hidden. */}
			<div className="flex h-9 shrink-0 items-center pl-1.5">
				{/* While peeking, the button keeps the sidebar open. */}
				<SidebarToggle when={peek ? "closed" : "open"} />
				<button
					type="button"
					data-sidebar-brand
					onClick={onHome}
					className="flex h-full min-w-0 flex-1 items-center gap-1.5 pr-3 pl-1.5 text-left text-control outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
				>
					<span className="font-semibold">orc</span>
				</button>
			</div>

			<div className="shrink-0 px-1.5 pb-1.5">
				<ModeSwitch mode={mode} />
			</div>

			{mode === "bots" ? (
				bots
			) : chatMode ? (
				<>
					<div className="shrink-0 px-1.5 pb-1">{schedulesLink}</div>
					<div className="flex h-8 shrink-0 items-center justify-between pr-1.5 pl-3">
						<span className="text-caption text-muted-foreground">Chats</span>
						<Button variant="quiet" size="icon-xs" aria-label="New chat" title="New chat" onClick={onNewPlainChat} disabled={!ready}>
							<MessageSquarePlus />
						</Button>
					</div>
					<ScrollArea className="min-h-0 flex-1">
						<nav aria-label="Chats" className="px-1.5 pb-2">
							<PlainChats
								daemons={daemons}
								sessions={sessions}
								unseenChats={unseenChats}
								selectedSessionId={selectedSessionId}
								onSelect={(id) => onSelectSession("", id)}
							/>
						</nav>
					</ScrollArea>
				</>
			) : (
				<>
			<div className="shrink-0 px-1.5 pb-1">
				<Pressable
					aria-current={boardSelected ? "page" : undefined}
					onClick={onBoard}
					className={cn(
						"flex h-8 w-full items-center gap-[7px] rounded-md pr-2.5 pl-[7px] text-control text-muted-foreground",
						"hover:bg-interactive-hover hover:text-foreground",
						boardSelected && "bg-interactive-active text-foreground hover:bg-interactive-active",
					)}
				>
					<SquareKanban aria-hidden size={14} className="shrink-0" />
					<span className="min-w-0 flex-1 truncate">Board</span>
					{waitingIdeas > 0 ? (
						<span className="text-caption text-passive tabular-nums" aria-label={`${waitingIdeas} ${waitingIdeas === 1 ? "idea" : "ideas"} waiting`}>
							{waitingIdeas}
						</span>
					) : null}
				</Pressable>
				{schedulesLink}
			</div>

			<div className="flex h-8 shrink-0 items-center justify-between pr-1.5 pl-3">
				<span className="text-caption text-muted-foreground">{flat ? "Chats" : "Projects"}</span>
				<div className="flex items-center gap-0.5">
					{/* Trial: the flat list of recent chats beside the project tree; this switches between them. */}
					<Button
						variant="quiet"
						size="icon-xs"
						aria-label={flat ? "Show chats by project" : "Show recent chats"}
						title={flat ? "Show chats by project" : "Show recent chats"}
						onClick={() => setSidebarLayout(flat ? "projects" : "recent")}
					>
						{flat ? <FolderTree /> : <ListIcon />}
					</Button>
					{flat ? (
						<Button variant="quiet" size="icon-xs" aria-label="New chat" title="New chat" onClick={() => openNewChat()} disabled={!ready || projects.length === 0}>
							<MessageSquarePlus />
						</Button>
					) : null}
					<Button variant="quiet" size="icon-xs" aria-label="Add project" title="Add project" onClick={onAdd} disabled={!ready || adding}>
						{adding ? <LoaderCircle className="animate-spin motion-reduce:animate-none" /> : flat ? <FolderPlus /> : <Plus />}
					</Button>
				</div>
			</div>

			<ScrollArea className="min-h-0 flex-1">
				<nav aria-label={flat ? "Chats" : "Projects"} className="px-1.5 pb-2">
					{flat ? (
						ready && !loading && projects.length === 0 ? (
							<p className="m-0 px-1.5 py-1 text-caption text-passive">No projects yet</p>
						) : (
							<RecentChats
								daemons={daemons}
								projects={projects}
								sessions={sessions}
								unseenChats={unseenChats}
								selectedSessionId={selectedSessionId}
								onSelectSession={onSelectSession}
							/>
						)
					) : groups.length === 1 && groups[0].daemon === null ? (
						ready && !loading && projects.length === 0 ? (
							<p className="m-0 px-1.5 py-1 text-caption text-passive">No projects yet</p>
						) : (
							<ul className="m-0 flex list-none flex-col p-0">{projects.map(renderProject)}</ul>
						)
					) : (
						<ul className="m-0 flex list-none flex-col gap-2 p-0">
							{groups.map(({ daemon, projects: group }) => {
								if (!daemon) return null;
								const list = projectsByDaemon.get(daemon.id);
								const note =
									daemon.state.phase !== "ready" ? statusLabel(daemon.state) : list?.loading ? null : group.length === 0 ? "No projects yet" : null;
								return (
									<li key={daemon.id}>
										{/* The daemon's name over its projects: only shown when there are several. */}
										<div className="flex h-7 items-center gap-1.5 px-1.5 text-caption text-muted-foreground" title={`${daemon.label}: ${statusLabel(daemon.state)}`}>
											<StatusGlyph state={daemon.state} size={12} />
											<span className="truncate">{daemon.label}</span>
										</div>
										{note ? (
											<p className="m-0 flex h-7 items-center pl-7 text-caption text-passive">{note}</p>
										) : (
											<ul aria-label={`Projects on ${daemon.label}`} className="m-0 flex list-none flex-col p-0">
												{group.map(renderProject)}
											</ul>
										)}
									</li>
								);
							})}
						</ul>
					)}
				</nav>
			</ScrollArea>
				</>
			)}

			{ready ? <UsageMeters usage={usage} /> : null}

			<div className="group/footer flex h-9 shrink-0 items-center gap-2 border-t border-border pr-1.5 pl-3 text-caption text-muted-foreground">
				<StatusGlyph state={overallState(daemons)} />
				<span className="min-w-0 flex-1 truncate" title={(daemons ?? []).map((d) => `${d.label}: ${statusLabel(d.state)}`).join("\n") || daemonsLabel(daemons)}>
					{daemonsLabel(daemons)}
				</span>
				<UpdateControl />
				<AppearanceMenu />
				<Button
					variant="quiet"
					size="icon-sm"
					aria-label={`Settings (${settingsShortcutLabel()})`}
					title={`Settings (${settingsShortcutLabel()})`}
					onClick={openSettings}
					className="size-6 shrink-0 rounded-(--radius-control)"
				>
					<Settings aria-hidden className="size-3.5" />
				</Button>
			</div>
		</aside>
	);
}

/** Code, Chat or Bots: which chats the app shows. They never mix. */
function ModeSwitch({ mode }: { mode: AppMode }) {
	const options: { value: AppMode; label: string; Icon: typeof Code2 }[] = [
		{ value: "code", label: "Code", Icon: Code2 },
		{ value: "chat", label: "Chat", Icon: MessagesSquare },
		{ value: "bots", label: "Bots", Icon: Bot },
	];
	return (
		<div role="radiogroup" aria-label="Mode" className="@container flex h-8 items-center gap-0.5 rounded-md bg-foreground/[0.05] p-0.5">
			{options.map(({ value, label, Icon }) => {
				const checked = value === mode;
				return (
					<button
						key={value}
						type="button"
						role="radio"
						aria-checked={checked}
						onClick={() => setAppMode(value)}
						className={cn(
							"flex h-full flex-1 items-center justify-center gap-1.5 rounded-[5px] text-control text-muted-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring",
							checked ? "bg-interactive-active text-foreground" : "hover:text-foreground",
						)}
					>
						{/* The narrowest sidebar has room for the words only. */}
						<Icon aria-hidden size={14} className="hidden @min-[190px]:block" />
						{label}
					</button>
				);
			})}
		</div>
	);
}

/**
 * Chat mode's list: the plain chats on every computer in one list, the one
 * with the latest message first, as the flat sidebar orders them. With
 * several computers each row has an icon for its own, but they are not grouped.
 */
function PlainChats({
	daemons,
	sessions,
	unseenChats,
	selectedSessionId,
	onSelect,
}: {
	daemons: Daemons;
	sessions: SessionView[];
	unseenChats: ReadonlySet<string>;
	selectedSessionId: string | null;
	onSelect: (id: string) => void;
}) {
	const chats = useMemo(() => recentChats(sessions, selectedSessionId), [sessions, selectedSessionId]);
	const daemonLabels = daemons && daemons.length > 1 ? new Map(daemons.map((d) => [d.id, d.label])) : null;
	if (chats.length === 0) {
		return <p className="m-0 px-1.5 py-1 text-caption text-passive">{sessions.length > 0 ? "No open chats" : "No chats yet"}</p>;
	}
	return (
		<ul aria-label="Chats" className="m-0 flex list-none flex-col gap-[5px] p-0">
			{chats.map((s) => {
				const current = s.id === selectedSessionId;
				const title = sessionTitle(s);
				const tint = current ? undefined : sessionRowTint(s, unseenChats.has(s.id));
				const computer = daemonLabels?.get(daemonOf(s.id));
				return (
					<ChatContextMenu key={s.id} session={s}>
						<li className="group/chat relative">
							<button
								type="button"
								aria-current={current ? "page" : undefined}
								title={`${title} (${statusText(s)})${computer ? `\nOn ${computer}` : ""}`}
								onClick={() => onSelect(s.id)}
								className={cn(
									"flex h-8 w-full items-center gap-2 rounded-md pr-1.5 pl-2 text-left text-label text-muted-foreground outline-none",
									"hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring group-hover/chat:text-foreground",
									!s.isTerminated && "group-hover/chat:pr-14 group-has-[:focus-visible]/chat:pr-14",
									current
										? "bg-interactive-active text-foreground hover:bg-interactive-active group-hover/chat:bg-interactive-active"
										: (tint?.row ?? "hover:bg-interactive-hover group-hover/chat:bg-interactive-hover"),
								)}
							>
								<SessionGlyph session={s} className={tint ? "text-current" : undefined} />
								{/* Before the title, so it stays put when the row makes room for its actions. */}
								{computer ? <HostIcon id={s.id} name={computer} className={tint ? "opacity-80" : "text-passive"} /> : null}
								<span className="min-w-0 flex-1 truncate">{title}</span>
							</button>
							{!s.isTerminated ? <ChatRowActions session={s} title={title} tint={tint} /> : null}
						</li>
					</ChatContextMenu>
				);
			})}
		</ul>
	);
}

/** 180–520px, the same ceiling as the details rail, so either side can grow and still leave the page visible. */
export const SIDEBAR_MIN_WIDTH = 180;
export const SIDEBAR_MAX_WIDTH = 520;
const SIDEBAR_DEFAULT_WIDTH = 240;
const WIDTH_KEY = "orc.sidebar-width";

function clampSidebarWidth(width: number): number {
	return Math.round(Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, width)));
}

/** The project sidebar's width, kept across restarts. A drag stores it once, when the pointer is released. */
function useSidebarWidth(): [number, (width: number, persist?: boolean) => void, () => void] {
	const [width, setWidth] = useState(() => {
		try {
			const stored = Number(localStorage.getItem(WIDTH_KEY));
			return Number.isFinite(stored) && stored > 0 ? clampSidebarWidth(stored) : SIDEBAR_DEFAULT_WIDTH;
		} catch {
			return SIDEBAR_DEFAULT_WIDTH;
		}
	});
	const latest = useRef(width);
	const save = () => {
		try {
			localStorage.setItem(WIDTH_KEY, String(latest.current));
		} catch {
			// Storage can be unavailable; the choice then lasts until the page reloads.
		}
	};
	/** `persist: false` while a drag is under way; `save` then stores the result once. */
	const update = (next: number, persist = true) => {
		const clamped = clampSidebarWidth(next);
		latest.current = clamped;
		setWidth(clamped);
		if (persist) save();
	};
	return [width, update, save];
}

/** Drag the sidebar's right edge to resize it; arrow keys do the same from the keyboard. */
function SidebarResizeHandle({ width, onResize, onResizeEnd }: { width: number; onResize: (width: number) => void; onResizeEnd: () => void }) {
	const drag = useRef<{ x: number; width: number } | null>(null);
	const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
		if (e.button !== 0) return;
		e.currentTarget.setPointerCapture(e.pointerId);
		drag.current = { x: e.clientX, width };
	};
	const endDrag = () => {
		if (!drag.current) return;
		drag.current = null;
		onResizeEnd();
	};
	return (
		<div
			role="separator"
			aria-orientation="vertical"
			aria-label="Resize sidebar"
			aria-valuemin={SIDEBAR_MIN_WIDTH}
			aria-valuemax={SIDEBAR_MAX_WIDTH}
			aria-valuenow={width}
			tabIndex={0}
			onPointerDown={onPointerDown}
			onPointerMove={(e) => {
				if (drag.current) onResize(clampSidebarWidth(drag.current.width + e.clientX - drag.current.x));
			}}
			onPointerUp={endDrag}
			onPointerCancel={endDrag}
			onKeyDown={(e) => {
				if (e.key === "ArrowRight") onResize(clampSidebarWidth(width + 16));
				else if (e.key === "ArrowLeft") onResize(clampSidebarWidth(width - 16));
				else return;
				e.preventDefault();
				onResizeEnd();
			}}
			className="group absolute inset-y-0 -right-1 z-10 w-2 cursor-col-resize outline-none"
		>
			<span className="pointer-events-none absolute inset-y-0 right-[3px] w-0.5 bg-ring opacity-0 transition-opacity duration-150 group-hover:opacity-60 group-focus-visible:opacity-100" />
		</div>
	);
}

const EXPANDED_KEY = "orc.sidebar.expanded-projects";

/**
 * Which projects show their chats, as their qualified ids, kept across
 * restarts. Ids stored before several daemons have no daemon in front: they
 * were this computer's.
 */
function useExpandedProjects(): {
	expanded: Set<string>;
	toggle: (id: string) => void;
	expand: (id: string) => void;
	keepOnly: (ids: string[], settled: (id: string) => boolean) => void;
} {
	const [expanded, setExpanded] = useState<Set<string>>(() => {
		try {
			const stored: unknown = JSON.parse(localStorage.getItem(EXPANDED_KEY) ?? "[]");
			const ids = Array.isArray(stored) ? stored.filter((id): id is string => typeof id === "string") : [];
			return new Set(ids.map((id) => (id.includes(":") ? id : qualify(LOCAL_DAEMON, id))));
		} catch {
			return new Set();
		}
	});
	const update = useCallback((change: (ids: Set<string>) => Set<string>) => {
		setExpanded((current) => {
			const next = change(current);
			if (next === current) return current;
			try {
				localStorage.setItem(EXPANDED_KEY, JSON.stringify([...next]));
			} catch {
				// Storage can be unavailable; the choice then lasts until the page reloads.
			}
			return next;
		});
	}, []);
	const toggle = useCallback(
		(id: string) =>
			update((ids) => {
				const next = new Set(ids);
				if (!next.delete(id)) next.add(id);
				return next;
			}),
		[update],
	);
	const expand = useCallback((id: string) => update((ids) => (ids.has(id) ? ids : new Set(ids).add(id))), [update]);
	/** Forget projects that are no longer registered, on the daemons whose lists `settled` says are complete. */
	const keepOnly = useCallback(
		(ids: string[], settled: (id: string) => boolean) =>
			update((current) => {
				const live = new Set(ids);
				const next = new Set([...current].filter((id) => live.has(id) || !settled(id)));
				return next.size === current.size ? current : next;
			}),
		[update],
	);
	return { expanded, toggle, expand, keepOnly };
}
