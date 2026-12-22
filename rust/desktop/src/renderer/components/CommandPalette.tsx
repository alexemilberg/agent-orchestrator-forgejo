import { useEffect, useMemo, useRef, useState } from "react";
import {
	AppWindow,
	CircleCheck,
	Archive,
	ArchiveArrowUp,
	CircleStop,
	Copy,
	FolderOpen,
	FolderPlus,
	Monitor,
	Moon,
	PanelLeft,
	Settings,
	Sun,
	Undo2,
	SquareKanban,
	CalendarClock,
	CalendarPlus,
} from "lucide-react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { ProjectSummary, SessionView } from "../../shared/bridge";
import { daemonOf } from "../../shared/daemon-ids";
import { getBridge } from "../bridge";
import { anotherDialogOpen } from "../lib/dialogs";
import { endsAtLabel, isDone, isFinished } from "../lib/ended-chats";
import { filterEntries, GROUP_LABELS, type PaletteEntry } from "../lib/palette";
import { isPaletteShortcut, newChatShortcutLabel, settingsShortcutLabel, shortcutLabel } from "../lib/shortcuts";
import { setThemeMode } from "../lib/theme";
import { openChatInNewWindow } from "./ChatContextMenu";
import { openScheduleDialog } from "./ScheduleDialog";
import { archiveChat, EndChatDialog, setChatFinished, unarchiveChat } from "./EndChat";
import { COMMAND_SURFACE, CommandList, type CommandItem } from "./CommandList";
import { sessionTitle } from "./SessionStatus";
import { openSettings } from "./SettingsDialog";
import { useSidebar } from "./SidebarToggle";

interface Item extends PaletteEntry, CommandItem {
	run: () => void;
}

/**
 * Ctrl+K: find a chat or project and go there, or run an action. What is
 * typed only searches. Chats are started from Ctrl+N, never from here.
 */
export function CommandPalette({
	projects,
	sessions,
	currentSession,
	daemonLabels,
	onOpenSession,
	onOpenProject,
	onAddProject,
	onOpenBoard,
	onOpenSchedules,
}: {
	projects: ProjectSummary[];
	sessions: SessionView[];
	currentSession: SessionView | undefined;
	/** Each daemon's name, when there are several: projects on two of them can share a name. */
	daemonLabels?: ReadonlyMap<string, string>;
	onOpenSession: (projectId: string, id: string) => void;
	onOpenProject: (id: string) => void;
	onAddProject: () => void;
	onOpenBoard: () => void;
	onOpenSchedules: () => void;
}) {
	const [open, setOpen] = useState(false);
	const [query, setQuery] = useState("");
	const [ending, setEnding] = useState<SessionView | null>(null);
	const sidebar = useSidebar();
	const openRef = useRef(open);
	openRef.current = open;

	const changeOpen = (next: boolean) => {
		setOpen(next);
		setQuery("");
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
		() => buildItems({ projects, sessions, currentSession, daemonLabels, sidebar, onOpenSession, onOpenProject, onAddProject, onOpenBoard, onOpenSchedules, onEnd: setEnding }),
		[projects, sessions, currentSession, daemonLabels, sidebar, onOpenSession, onOpenProject, onAddProject, onOpenBoard, onOpenSchedules],
	);
	const items = useMemo(() => filterEntries(entries, query), [entries, query]);
	const searching = query.trim() !== "";

	return (
		<>
			<Dialog open={open} onOpenChange={changeOpen}>
				<DialogContent showCloseButton={false} className={COMMAND_SURFACE}>
					<DialogTitle className="sr-only">Command palette</DialogTitle>
					<DialogDescription className="sr-only">Find a chat or project, or run an action.</DialogDescription>
					<CommandList
						items={items}
						query={query}
						onQueryChange={setQuery}
						onRun={(item) => {
							changeOpen(false);
							item.run();
						}}
						label="Results"
						placeholder="Search chats, projects and actions…"
						header={(item, i) => (i === 0 || items[i - 1].group !== item.group ? GROUP_LABELS[item.group][searching ? "searching" : "empty"] : null)}
						footer={
							<>
								<span className="flex-1">↑↓ to move · Enter to open · Esc to close</span>
								<span>{newChatShortcutLabel()} new chat</span>
							</>
						}
					/>
				</DialogContent>
			</Dialog>
			{ending ? <EndChatDialog sessionId={ending.id} title={sessionTitle(ending)} open onOpenChange={(o) => !o && setEnding(null)} /> : null}
		</>
	);
}

function lastActive(s: SessionView): number {
	const t = Date.parse(s.activity?.lastActivityAt || s.createdAt);
	return Number.isNaN(t) ? 0 : t;
}

function buildItems({
	projects,
	sessions,
	currentSession,
	daemonLabels,
	sidebar,
	onOpenSession,
	onOpenProject,
	onAddProject,
	onOpenBoard,
	onOpenSchedules,
	onEnd,
}: {
	projects: ProjectSummary[];
	sessions: SessionView[];
	currentSession: SessionView | undefined;
	daemonLabels?: ReadonlyMap<string, string>;
	sidebar: { open: boolean; toggle: () => void; absent?: boolean };
	onOpenSession: (projectId: string, id: string) => void;
	onOpenProject: (id: string) => void;
	onAddProject: () => void;
	onOpenBoard: () => void;
	onOpenSchedules: () => void;
	onEnd: (session: SessionView) => void;
}): Item[] {
	// No new-chat entries: starting a chat is Ctrl+N's job.
	const items: Item[] = [];
	const byId = new Map(projects.map((p) => [p.id, p]));
	const daemonLabel = (id: string) => daemonLabels?.get(daemonOf(id));

	// This chat: what its right-click menu offers, and its branch.
	const s = currentSession;
	if (s) {
		if (s.isTerminated) {
			// Nothing to change on an ended chat.
		} else if (s.endsAt) {
			items.push({ id: "chat:undo-done", group: "chat", label: "Undo done", keywords: ["reopen", "keep"], whenEmpty: true, icon: Undo2, hint: `Ends ${endsAtLabel(s.endsAt)}`, run: () => void setChatFinished(s, false) });
		} else {
			items.push(
				{ id: "chat:done", group: "chat", label: "Mark chat as done", keywords: ["end", "finish", "complete"], whenEmpty: true, icon: CircleCheck, hint: "Ends in 12 h", run: () => void setChatFinished(s, true) },
				s.doneAt
					? { id: "chat:unarchive", group: "chat", label: "Unarchive chat", keywords: ["reopen", "restore"], whenEmpty: true, icon: ArchiveArrowUp, run: () => void unarchiveChat(s) }
					: { id: "chat:archive", group: "chat", label: "Archive chat…", keywords: ["hide", "keep"], whenEmpty: true, icon: Archive, run: () => archiveChat(s) },
			);
		}
		items.push({ id: "chat:window", group: "chat", label: "Open chat in new window", whenEmpty: true, icon: AppWindow, run: () => openChatInNewWindow(s) });
		if (!s.isTerminated) {
			items.push({ id: "chat:schedule", group: "chat", label: "Schedule a follow-up…", keywords: ["later", "remind", "cron", "timer"], icon: CalendarPlus, run: () => openScheduleDialog({ session: s }) });
		}
		if (s.branch) {
			const branch = s.branch;
			items.push({ id: "chat:branch", group: "chat", label: "Copy branch name", keywords: [branch], icon: Copy, hint: branch, run: () => void getBridge().copyText(branch) });
		}
		// Only for a chat marked done: one that should not wait out its 12 hours.
		if (s.endsAt && !s.isTerminated) {
			items.push({ id: "chat:end", group: "chat", label: "End chat now…", keywords: ["stop", "terminate", "kill", "remove worktree"], icon: CircleStop, run: () => onEnd(s) });
		}
	}

	// Chats: open ones show with nothing typed; archived and done ones only when searched for.
	for (const c of sessions) {
		const project = byId.get(c.projectId);
		const tier = isFinished(c) ? 2 : isDone(c) ? 1 : 0;
		const state = isFinished(c) ? "Done" : isDone(c) ? "Archived" : null;
		items.push({
			id: `session:${c.id}`,
			group: "chats",
			label: sessionTitle(c),
			keywords: [project?.name ?? "", c.branch ?? "", daemonLabel(c.id) ?? ""],
			whenEmpty: tier === 0 && c.id !== s?.id,
			tier,
			recency: lastActive(c),
			session: c,
			hint: [project?.name, daemonLabel(c.id), state].filter(Boolean).join(" · "),
			run: () => onOpenSession(c.projectId, c.id),
		});
	}

	for (const p of projects) {
		const hint = [daemonLabel(p.id), p.folderMissing ? "Folder missing" : null].filter(Boolean).join(" · ");
		items.push({
			id: `project:${p.id}`,
			group: "projects",
			label: p.name,
			keywords: [p.path, "project", daemonLabel(p.id) ?? ""],
			icon: FolderOpen,
			hint: hint || undefined,
			run: () => onOpenProject(p.id),
		});
	}

	items.push(
		{ id: "act:board", group: "actions", label: "Open board", keywords: ["ideas", "kanban", "notes"], icon: SquareKanban, run: onOpenBoard },
		{ id: "act:schedules", group: "actions", label: "Open schedules", keywords: ["cron", "timer", "recurring", "automation"], icon: CalendarClock, run: onOpenSchedules },
		{ id: "act:new-schedule", group: "actions", label: "New schedule…", keywords: ["cron", "timer", "recurring", "automation", "later"], icon: CalendarPlus, run: () => openScheduleDialog({ projectId: currentSession?.projectId }) },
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
