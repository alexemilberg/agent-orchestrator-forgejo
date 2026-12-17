import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import {
	AppWindow,
	CircleCheck,
	CircleStop,
	Copy,
	FolderOpen,
	FolderPlus,
	Monitor,
	Moon,
	PanelLeft,
	Plus,
	RotateCcw,
	Search,
	Settings,
	Sun,
	type LucideIcon,
} from "lucide-react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { cn } from "@/lib/utils";
import type { ProjectSummary, SessionView } from "../../shared/bridge";
import { getBridge } from "../bridge";
import { anotherDialogOpen } from "../lib/dialogs";
import { isDone } from "../lib/ended-chats";
import { filterEntries, GROUP_LABELS, keepActive, type PaletteEntry } from "../lib/palette";
import { isPaletteShortcut, newChatShortcutLabel, settingsShortcutLabel, shortcutLabel } from "../lib/shortcuts";
import { setThemeMode } from "../lib/theme";
import { openChatInNewWindow, setChatDone } from "./ChatContextMenu";
import { EndChatDialog } from "./EndChat";
import { openNewChat } from "./NewChatDialog";
import { SessionGlyph, sessionTitle } from "./SessionStatus";
import { openSettings } from "./SettingsDialog";
import { useSidebar } from "./SidebarToggle";

interface Item extends PaletteEntry {
	icon?: LucideIcon;
	session?: SessionView;
	/** Muted, at the row's end: a chat's project and state, an action's keys. */
	hint?: string;
	shortcut?: string;
	run: () => void;
}

/**
 * Ctrl+K: find a chat or project and go there, or run an action. What is
 * typed only searches; starting a chat opens the new-chat composer (Ctrl+N).
 */
export function CommandPalette({
	projects,
	sessions,
	currentProjectId,
	currentSession,
	onOpenSession,
	onOpenProject,
	onAddProject,
}: {
	projects: ProjectSummary[];
	sessions: SessionView[];
	currentProjectId: string | null;
	currentSession: SessionView | undefined;
	onOpenSession: (projectId: string, id: string) => void;
	onOpenProject: (id: string) => void;
	onAddProject: () => void;
}) {
	const [open, setOpen] = useState(false);
	const [query, setQuery] = useState("");
	const [activeId, setActiveId] = useState<string | null>(null);
	const [ending, setEnding] = useState<SessionView | null>(null);
	const sidebar = useSidebar();
	const listId = useId();
	const listRef = useRef<HTMLDivElement>(null);
	const openRef = useRef(open);
	openRef.current = open;

	const changeOpen = (next: boolean) => {
		setOpen(next);
		setQuery("");
		setActiveId(null);
	};
	const changeOpenRef = useRef(changeOpen);
	changeOpenRef.current = changeOpen;

	useEffect(() => {
		const onKeyDown = (e: KeyboardEvent) => {
			if (!isPaletteShortcut(e)) return;
			// Not over another dialog (Settings, the new-chat composer): the two would fight over focus.
			if (!openRef.current && anotherDialogOpen()) return;
			e.preventDefault();
			changeOpenRef.current(!openRef.current);
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, []);

	const entries = useMemo(
		() => buildItems({ projects, sessions, currentProjectId, currentSession, sidebar, onOpenSession, onOpenProject, onAddProject, onEnd: setEnding }),
		[projects, sessions, currentProjectId, currentSession, sidebar, onOpenSession, onOpenProject, onAddProject],
	);
	const items = useMemo(() => filterEntries(entries, query), [entries, query]);
	const searching = query.trim() !== "";
	const active = keepActive(items, activeId);
	const activeIndex = items.findIndex((i) => i.id === active);

	useEffect(() => {
		if (active) listRef.current?.querySelector(`[data-id="${CSS.escape(active)}"]`)?.scrollIntoView({ block: "nearest" });
	}, [active]);

	const run = (item: Item | undefined) => {
		if (!item) return;
		changeOpen(false);
		item.run();
	};

	const onKeyDown = (e: React.KeyboardEvent) => {
		if (e.nativeEvent.isComposing || items.length === 0) return;
		const move = (to: number) => {
			e.preventDefault();
			setActiveId(items[(to + items.length) % items.length].id);
		};
		if (e.key === "ArrowDown") move(activeIndex + 1);
		else if (e.key === "ArrowUp") move(activeIndex - 1);
		else if (e.key === "Home" && e.ctrlKey) move(0);
		else if (e.key === "End" && e.ctrlKey) move(items.length - 1);
		else if (e.key === "Enter") {
			e.preventDefault();
			run(items[activeIndex]);
		}
	};

	return (
		<>
			<Dialog open={open} onOpenChange={changeOpen}>
				<DialogContent
					showCloseButton={false}
					// The Cmd+K surface (DESIGN.md): glass, and no animation for a surface opened by keyboard many times a day.
					className={cn(
						"top-(--size-command-palette-top) w-[min(var(--size-command-palette),calc(100vw-2rem))] max-w-none translate-y-0 gap-0 overflow-hidden p-0",
						"rounded-(--radius-command-palette) border-(--color-border-command-palette) bg-(--color-bg-command-palette) shadow-(--shadow-command-palette) backdrop-blur-(--blur-overlay-glass)",
						"[@media(prefers-reduced-transparency:reduce)]:bg-overlay [@media(prefers-reduced-transparency:reduce)]:backdrop-blur-none",
						"data-[state=open]:animate-none data-[state=closed]:animate-none",
					)}
					onKeyDown={onKeyDown}
				>
					<DialogTitle className="sr-only">Command palette</DialogTitle>
					<DialogDescription className="sr-only">Find a chat or project, or run an action.</DialogDescription>
					<div className="flex items-center gap-2.5 border-b border-border px-(--size-command-pad-x)">
						<Search aria-hidden size={16} className="shrink-0 text-(--color-text-command-muted)" />
						<input
							autoFocus
							value={query}
							onChange={(e) => {
								setQuery(e.target.value);
								setActiveId(null);
							}}
							role="combobox"
							aria-expanded
							aria-controls={listId}
							aria-activedescendant={active ? `${listId}-${active}` : undefined}
							placeholder="Search chats, projects and actions…"
							className="h-12 min-w-0 flex-1 bg-transparent text-(length:--font-size-command-input) text-(--color-text-command-item) outline-none placeholder:text-(--color-text-command-placeholder)"
						/>
					</div>
					<div
						ref={listRef}
						id={listId}
						role="listbox"
						aria-label="Results"
						className="max-h-[min(var(--size-command-palette-list-max),var(--size-command-palette-list-vh))] overflow-y-auto p-(--size-command-item-inset)"
					>
						{items.map((item, i) => {
							const header = i === 0 || items[i - 1].group !== item.group ? GROUP_LABELS[item.group][searching ? "searching" : "empty"] : null;
							return (
								<div key={item.id} role="presentation">
									{header ? <div className="px-2 pt-2 pb-1 text-caption text-(--color-text-command-muted)">{header}</div> : null}
									<PaletteRow
										id={`${listId}-${item.id}`}
										item={item}
										active={item.id === active}
										onHover={() => setActiveId(item.id)}
										onRun={() => run(item)}
									/>
								</div>
							);
						})}
						{items.length === 0 ? <p className="m-0 px-2 py-3 text-label text-muted-foreground">Nothing matches.</p> : null}
					</div>
					<div className="flex items-center gap-3 border-t border-border px-(--size-command-pad-x) py-1.5 text-caption text-(--color-text-command-muted)">
						<span className="flex-1">↑↓ to move · Enter to open · Esc to close</span>
						<span>{newChatShortcutLabel()} new chat</span>
					</div>
				</DialogContent>
			</Dialog>
			{ending ? <EndChatDialog sessionId={ending.id} title={sessionTitle(ending)} open onOpenChange={(o) => !o && setEnding(null)} /> : null}
		</>
	);
}

function PaletteRow({ id, item, active, onHover, onRun }: { id: string; item: Item; active: boolean; onHover: () => void; onRun: () => void }) {
	const Icon = item.icon;
	let lead: ReactNode = null;
	if (item.session) lead = <SessionGlyph session={item.session} />;
	else if (Icon) lead = <Icon aria-hidden size={14} className="shrink-0 text-(--color-text-command-muted)" />;
	return (
		<div
			id={id}
			data-id={item.id}
			role="option"
			aria-selected={active}
			// The pointer takes the highlight only when it moves, not when the list scrolls under it.
			onMouseMove={active ? undefined : onHover}
			onClick={onRun}
			className={cn(
				"flex h-8 cursor-default items-center gap-2.5 rounded-(--radius-command-item) pr-2 pl-(--size-command-item-pad-l) text-control text-(--color-text-command-item)",
				active && "bg-(--color-bg-command-item-active)",
			)}
		>
			<span className="flex w-3.5 shrink-0 justify-center">{lead}</span>
			<span className="min-w-0 flex-1 truncate">{item.label}</span>
			{item.hint ? <span className="max-w-(--size-command-subtitle-max) shrink-0 truncate text-caption text-(--color-text-command-muted)">{item.hint}</span> : null}
			{item.shortcut ? <kbd className="shrink-0 font-sans text-caption text-(--color-text-command-muted)">{item.shortcut}</kbd> : null}
		</div>
	);
}

function lastActive(s: SessionView): number {
	const t = Date.parse(s.activity?.lastActivityAt || s.createdAt);
	return Number.isNaN(t) ? 0 : t;
}

function buildItems({
	projects,
	sessions,
	currentProjectId,
	currentSession,
	sidebar,
	onOpenSession,
	onOpenProject,
	onAddProject,
	onEnd,
}: {
	projects: ProjectSummary[];
	sessions: SessionView[];
	currentProjectId: string | null;
	currentSession: SessionView | undefined;
	sidebar: { open: boolean; toggle: () => void; absent?: boolean };
	onOpenSession: (projectId: string, id: string) => void;
	onOpenProject: (id: string) => void;
	onAddProject: () => void;
	onEnd: (session: SessionView) => void;
}): Item[] {
	const items: Item[] = [];
	const byId = new Map(projects.map((p) => [p.id, p]));
	const startable = projects.filter((p) => !p.folderMissing);
	const current = startable.find((p) => p.id === currentProjectId);

	// New chat: opens the composer, never starts one by itself.
	items.push({
		id: "new",
		group: "new",
		label: current ? `New chat in ${current.name}` : "New chat",
		keywords: ["start", "create", "chat"],
		whenEmpty: true,
		icon: Plus,
		shortcut: newChatShortcutLabel(),
		run: () => openNewChat({ projectId: current?.id }),
	});
	for (const p of startable) {
		if (p === current) continue;
		items.push({ id: `new:${p.id}`, group: "new", label: `New chat in ${p.name}`, keywords: ["start", "create"], icon: Plus, run: () => openNewChat({ projectId: p.id }) });
	}

	// This chat: what its right-click menu offers, and its branch.
	const s = currentSession;
	if (s) {
		if (!s.isTerminated) {
			items.push(
				s.doneAt
					? { id: "chat:reopen", group: "chat", label: "Reopen chat", keywords: ["undone"], whenEmpty: true, icon: RotateCcw, run: () => void setChatDone(s, false) }
					: { id: "chat:done", group: "chat", label: "Mark chat as done", keywords: ["finish", "complete"], whenEmpty: true, icon: CircleCheck, run: () => void setChatDone(s, true) },
			);
		}
		items.push({ id: "chat:window", group: "chat", label: "Open chat in new window", whenEmpty: true, icon: AppWindow, run: () => openChatInNewWindow(s) });
		if (s.branch) {
			const branch = s.branch;
			items.push({ id: "chat:branch", group: "chat", label: "Copy branch name", keywords: [branch], icon: Copy, hint: branch, run: () => void getBridge().copyText(branch) });
		}
		if (!s.isTerminated) {
			items.push({ id: "chat:end", group: "chat", label: "End chat…", keywords: ["stop", "terminate", "kill"], icon: CircleStop, run: () => onEnd(s) });
		}
	}

	// Chats: open ones show with nothing typed; done and ended ones only when searched for.
	for (const c of sessions) {
		const project = byId.get(c.projectId);
		const tier = c.isTerminated ? 2 : isDone(c) ? 1 : 0;
		const state = c.isTerminated ? "Ended" : isDone(c) ? "Done" : null;
		items.push({
			id: `session:${c.id}`,
			group: "chats",
			label: sessionTitle(c),
			keywords: [project?.name ?? "", c.branch ?? ""],
			whenEmpty: tier === 0 && c.id !== s?.id,
			tier,
			recency: lastActive(c),
			session: c,
			hint: [project?.name, state].filter(Boolean).join(" · "),
			run: () => onOpenSession(c.projectId, c.id),
		});
	}

	for (const p of projects) {
		items.push({ id: `project:${p.id}`, group: "projects", label: p.name, keywords: [p.path, "project"], icon: FolderOpen, hint: p.folderMissing ? "Folder missing" : undefined, run: () => onOpenProject(p.id) });
	}

	items.push(
		{ id: "act:add-project", group: "actions", label: "Add project…", keywords: ["folder", "open", "repository"], icon: FolderPlus, run: onAddProject },
		{ id: "act:settings", group: "actions", label: "Open settings", keywords: ["preferences"], icon: Settings, shortcut: settingsShortcutLabel(), run: openSettings },
	);
	if (!sidebar.absent) {
		items.push({ id: "act:sidebar", group: "actions", label: sidebar.open ? "Hide sidebar" : "Show sidebar", keywords: ["toggle", "panel"], icon: PanelLeft, shortcut: shortcutLabel("sidebar"), run: sidebar.toggle });
	}
	items.push(
		{ id: "act:theme-light", group: "actions", label: "Use light theme", keywords: ["appearance", "mode"], icon: Sun, run: () => setThemeMode("light") },
		{ id: "act:theme-dark", group: "actions", label: "Use dark theme", keywords: ["appearance", "mode"], icon: Moon, run: () => setThemeMode("dark") },
		{ id: "act:theme-system", group: "actions", label: "Use system theme", keywords: ["appearance", "mode", "auto"], icon: Monitor, run: () => setThemeMode("system") },
	);
	return items;
}
