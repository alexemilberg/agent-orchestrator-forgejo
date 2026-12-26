import { useEffect, useMemo, useRef, useState } from "react";
import type { DaemonState } from "../shared/bridge";
import { daemonOf } from "../shared/daemon-ids";
import { getBridge } from "./bridge";
import { useAllSessions, useBots, useDaemons, useProjects, useSchedules, useSessions } from "./hooks";
import { api, describeError } from "./lib/api";
import { usePageVisible, useUnseenChats } from "./lib/unseen-chats";
import { usePruneIdeas } from "./lib/board";
import { onChatClosed } from "./lib/closed-chats";
import { BoardPage } from "./components/BoardPage";
import { ChatPage } from "./components/ChatPage";
import { CommandPalette } from "./components/CommandPalette";
import { HomePage } from "./components/HomePage";
import { BotsPage } from "./components/BotsPage";
import { BotsSidebar } from "./components/BotsSidebar";
import { PlainChatHome } from "./components/PlainChatHome";
import { isBotSession, selectBot, shownBot, useSelectedBot } from "./lib/bots";
import { chatsFor, setAppMode, useAppMode, type AppMode } from "./lib/app-mode";
import { NewChatHost } from "./components/NewChatDialog";
import { ArchiveChatHost } from "./components/EndChat";
import { AddProjectDialog, type RegisterProject } from "./components/AddProjectDialog";
import { Page, type Notice } from "./components/PageLayout";
import { ProjectPage } from "./components/ProjectPage";
import { ScheduleDialogHost } from "./components/ScheduleDialog";
import { SchedulesPage } from "./components/SchedulesPage";
import { schedulesFor } from "./lib/schedules";
import { Sidebar } from "./components/Sidebar";
import { SidebarProvider, useSidebarState } from "./components/SidebarToggle";
import { WindowFrame } from "./components/WindowFrame";
import { useEdgePeek } from "./components/EdgePeek";
import { LoaderCircle } from "lucide-react";

/**
 * Project and chat pages remember which project-list version was current
 * when they opened, so a list from before (such as one racing a fresh add)
 * does not count as the project having gone. Ids are qualified
 * (`<daemonId>:<id>`): the project's daemon is in its id.
 */
type View =
	| { kind: "home" }
	| { kind: "board" }
	| { kind: "schedules" }
	| { kind: "project"; id: string; since: number }
	| { kind: "session"; projectId: string; id: string; since: number }
	/** A plain chat (chat mode): no project; its id names its daemon. */
	| { kind: "plain"; id: string };

const STARTING: DaemonState = { phase: "starting" };

export function App() {
	const daemons = useDaemons();
	const sidebar = useSidebarState();
	const peek = useEdgePeek("left", !sidebar.open);
	const { projects, loading, settled, byDaemon, version, refresh } = useProjects(daemons);
	const [view, setView] = useState<View>({ kind: "home" });
	const [adding, setAdding] = useState(false);
	const [addOpen, setAddOpen] = useState(false);
	const [notice, setNotice] = useState<Notice | null>(null);

	const projectId = view.kind === "project" ? view.id : view.kind === "session" ? view.projectId : null;
	const project = projectId ? projects.find((p) => p.id === projectId) : undefined;
	// The daemon the page's project is on: its chats run there.
	const viewDaemonId = projectId ? daemonOf(projectId) : null;
	const projectDaemon = viewDaemonId ? daemons?.find((d) => d.id === viewDaemonId) : undefined;
	const daemonState = projectDaemon?.state ?? STARTING;
	const { sessions, refresh: refreshSessions } = useSessions(project ? project.id : null, daemonState);
	const allSessions = useAllSessions(daemons);
	// Code, chat or bots mode: each lists only its own chats.
	const mode = useAppMode();
	const codeSessions = useMemo(() => chatsFor("code", allSessions), [allSessions]);
	const modeSessions = useMemo(() => (mode === "code" ? codeSessions : chatsFor(mode, allSessions)), [mode, allSessions, codeSessions]);
	const plainSession = view.kind === "plain" ? allSessions.find((s) => s.id === view.id) : undefined;
	const plainDaemon = view.kind === "plain" ? daemons?.find((d) => d.id === daemonOf(view.id)) : undefined;
	const schedules = useSchedules(daemons);
	const botList = useBots(daemons);
	const bot = shownBot(botList.bots, useSelectedBot());
	// Names for telling projects on different daemons apart, when there are several.
	const labelKey = (daemons ?? []).map((d) => `${d.id}=${d.label}`).join("\n");
	const daemonLabels = useMemo(
		// Rebuilt when the names change, not on every new list.
		() => (daemons && daemons.length > 1 ? new Map(daemons.map((d) => [d.id, d.label])) : undefined),
		[labelKey],
	);
	// Here, not in the sidebar: a hidden sidebar unmounts, and chats still finish meanwhile.
	// A plain chat on screen counts as seen too; nothing does while the window is hidden (in the tray) or minimised.
	const pageVisible = usePageVisible();
	const unseenChats = useUnseenChats(allSessions, pageVisible && (view.kind === "session" || view.kind === "plain") ? view.id : null);
	// Here too: the board's stored ideas are tidied whether or not it is open.
	usePruneIdeas(allSessions);
	const session = view.kind === "session" ? sessions.find((s) => s.id === view.id) : undefined;

	// Leave a page once its daemon's list, loaded after the page opened, no
	// longer has its project (removed here or elsewhere), or once the app is no
	// longer connected to that daemon at all. A daemon that is down keeps the
	// page. Chats are never deleted, only ended.
	const viewList = viewDaemonId ? byDaemon.get(viewDaemonId) : undefined;
	const daemonGone = daemons !== null && viewDaemonId !== null && !projectDaemon;
	useEffect(() => {
		if (view.kind === "home" || view.kind === "board" || view.kind === "schedules" || view.kind === "plain" || project) return;
		if (daemonGone || (viewList && !viewList.loading && viewList.error === null && viewList.loadedAt > view.since)) setView({ kind: "home" });
	}, [view, project, viewList, daemonGone]);

	// Read through a ref: these also run after awaits, when the render-time
	// value would be stale.
	const versionRef = useRef(version);
	versionRef.current = version;
	// The mode whose page is on screen. Opening the other mode's page (from
	// Ctrl+K, the new-chat dialog, a just-added project) switches to that mode
	// first; noting it here keeps the switch from sending the page home.
	const shownMode = useRef(mode);
	const enterMode = (next: AppMode) => {
		if (shownMode.current === next) return;
		shownMode.current = next;
		setAppMode(next);
	};
	const openProject = (id: string) => {
		enterMode("code");
		setView({ kind: "project", id, since: versionRef.current });
	};
	const openBoard = () => {
		enterMode("code");
		setView({ kind: "board" });
	};
	// Code and chat mode have a Schedules page, each listing its own schedules: it opens in the current mode.
	const openSchedules = () => {
		if (mode === "bots") enterMode("code");
		setView({ kind: "schedules" });
	};
	// A chat without a project is a plain chat, or a bot's.
	const openSession = (projectId: string, id: string) => {
		if (isBotSession(projectId, id)) {
			enterMode("bots");
			selectBot(id);
			setView({ kind: "home" });
			return;
		}
		enterMode(projectId ? "code" : "chat");
		setView(projectId ? { kind: "session", projectId, id, since: versionRef.current } : { kind: "plain", id });
	};

	// Leave a plain chat that is gone: its daemon was removed, or the chat,
	// once seen, is no longer in that daemon's loaded list. A new chat not
	// listed yet keeps its page.
	const seenPlain = useRef<string | null>(null);
	useEffect(() => {
		if (plainSession) seenPlain.current = plainSession.id;
	}, [plainSession]);
	const plainDaemonId = view.kind === "plain" ? daemonOf(view.id) : null;
	const plainListed = plainDaemonId !== null && allSessions.some((s) => daemonOf(s.id) === plainDaemonId);
	useEffect(() => {
		if (view.kind !== "plain" || daemons === null) return;
		const daemonRemoved = !plainDaemon;
		const chatGone = seenPlain.current === view.id && !plainSession && plainListed;
		if (daemonRemoved || chatGone) setView({ kind: "home" });
	}, [view, daemons, plainDaemon, plainSession, plainListed]);

	// Marking the chat on screen done, or ending it, leaves it for its project page (a plain chat for a new one).
	useEffect(
		() =>
			onChatClosed((id) =>
				setView((v) =>
					v.kind === "session" && v.id === id
						? { kind: "project", id: v.projectId, since: versionRef.current }
						: v.kind === "plain" && v.id === id
							? { kind: "home" }
							: v,
				),
			),
		[],
	);

	// Switching modes (the sidebar's switch, another window) leaves the other
	// mode's page: its home is where the new mode starts.
	useEffect(() => {
		if (shownMode.current === mode) return;
		shownMode.current = mode;
		setNotice(null);
		setView({ kind: "home" });
	}, [mode]);

	const go = (next: () => void) => {
		setNotice(null);
		next();
	};

	/** The mode's start page; in chat and bots mode it is also where a new one is made. */
	const goHome = () => {
		if (mode === "bots") selectBot(null);
		go(() => setView({ kind: "home" }));
	};

	const addProject = () => {
		setNotice(null);
		setAddOpen(true);
	};

	// A clicked notification: show its chat. Also asked on mount, for a window
	// the click opened.
	const showChat = useRef(openSession);
	showChat.current = (projectId, id) => go(() => openSession(projectId, id));
	useEffect(() => {
		const take = () =>
			void getBridge()
				.takeChatToOpen()
				.then((chat) => {
					if (chat) showChat.current(chat.projectId, chat.sessionId);
				});
		take();
		return getBridge().onChatToOpen(take);
	}, []);

	// The chat on screen: its notification goes once this window is focused.
	const shownChat = view.kind === "session" || view.kind === "plain" ? view.id : mode === "bots" && view.kind === "home" ? (bot?.id ?? null) : null;
	useEffect(() => void getBridge().setShownChat(shownChat), [shownChat]);

	/** Registers a folder (picked, browsed or just cloned) and opens its project. */
	const registerProject: RegisterProject = async (daemonId, path, extra) => {
		setAdding(true);
		setNotice(null);
		const res = await api.addProject(daemonId, path, extra);
		setAdding(false);
		if (res.ok) {
			await refresh(daemonId);
			openProject(res.data.project.id);
			return { ok: true };
		}
		const existing = res.error.details?.existingProjectId;
		if (res.error.code === "PATH_ALREADY_REGISTERED" && typeof existing === "string") {
			openProject(existing);
			setNotice({ tone: "info", message: "This folder is already a project." });
			return { ok: true };
		}
		const { message, fix } = describeError(res.error);
		return { ok: false, message: fix ? `${message} ${fix}` : message };
	};

	let page;
	if (view.kind === "plain") {
		page = plainSession ? (
			<ChatPage key={plainSession.id} session={plainSession} daemon={plainDaemon?.state ?? STARTING} />
		) : (
			<Page title="Chat">
				<div role="status" className="flex items-center gap-2 text-label text-muted-foreground">
					<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
					Opening the chat
				</div>
			</Page>
		);
	} else if (view.kind === "schedules") {
		page = (
			<SchedulesPage
				state={schedules}
				mode={mode}
				canCreate={mode === "chat" ? (daemons ?? []).some((d) => d.state.phase === "ready") : projects.length > 0}
				projects={projects}
				sessions={allSessions}
				daemonLabels={daemonLabels}
				onOpenSession={(projectId, id) => go(() => openSession(projectId, id))}
			/>
		);
	} else if (mode === "bots") {
		page = <BotsPage daemons={daemons} list={botList} bot={bot} schedules={schedules} visible={pageVisible} />;
	} else if (mode === "chat") {
		page = <PlainChatHome daemons={daemons} onStarted={(id) => go(() => setView({ kind: "plain", id }))} />;
	} else if (view.kind === "session" && project) {
		page = session ? (
			<ChatPage key={session.id} session={session} daemon={daemonState} />
		) : (
			<Page title="Chat">
				<div role="status" className="flex items-center gap-2 text-label text-muted-foreground">
					<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
					Opening the chat
				</div>
			</Page>
		);
	} else if (view.kind === "board") {
		page = <BoardPage projects={projects} sessions={codeSessions} daemonLabels={daemonLabels} onOpenSession={(projectId, id) => go(() => openSession(projectId, id))} />;
	} else if (project) {
		page = (
			<ProjectPage
				key={project.id}
				summary={project}
				sessions={sessions}
				notice={notice}
				onDismissNotice={() => setNotice(null)}
				onRemoved={() => {
					void refresh(daemonOf(project.id));
					go(() => setView({ kind: "home" }));
				}}
				onOpenSession={(id) => {
					refreshSessions();
					go(() => openSession(project.id, id));
				}}
			/>
		);
	} else {
		page = (
			<HomePage
				daemons={daemons}
				projectCount={projects.length}
				loading={loading}
				adding={adding}
				notice={notice}
				onDismissNotice={() => setNotice(null)}
				onAdd={addProject}
			/>
		);
	}

	return (
		<SidebarProvider value={sidebar}>
			<WindowFrame>
				<div ref={peek.anchorRef} className="relative flex h-full min-h-0">
					{/* Hidden, the sidebar mounts once it first peeks from the left edge, then slides out and back. */}
					{sidebar.open || peek.mounted ? (
						<Sidebar
							peek={sidebar.open ? undefined : { shown: peek.shown, ref: peek.panelRef }}
							daemons={daemons}
							projects={projects}
							projectsByDaemon={byDaemon}
							loading={loading}
							selectedId={view.kind === "project" ? (project?.id ?? null) : null}
							activeProjectId={project?.id ?? null}
							sessions={modeSessions}
							unseenChats={unseenChats}
							selectedSessionId={view.kind === "session" || view.kind === "plain" ? view.id : null}
							mode={mode}
							bots={<BotsSidebar list={botList} shown={bot} daemonLabels={daemonLabels} />}
							onNewPlainChat={() => go(() => setView({ kind: "home" }))}
							adding={adding}
							onHome={goHome}
							boardSelected={view.kind === "board"}
							onBoard={() => go(openBoard)}
							schedulesSelected={view.kind === "schedules"}
							scheduleCount={schedulesFor(mode, schedules.schedules).filter((s) => s.enabled).length}
							onSchedules={() => go(openSchedules)}
							onSelect={(id) => go(() => openProject(id))}
							onSelectSession={(projectId, id) => go(() => openSession(projectId, id))}
							onAdd={addProject}
						/>
					) : null}
					<main className="flex min-w-0 flex-1 flex-col">{page}</main>
				</div>
				<CommandPalette
					projects={projects}
					sessions={codeSessions}
					currentSession={session}
					daemonLabels={daemonLabels}
					onOpenSession={(projectId, id) => go(() => openSession(projectId, id))}
					onOpenProject={(id) => go(() => openProject(id))}
					onAddProject={() => void addProject()}
					onOpenBoard={() => go(openBoard)}
					onOpenSchedules={() => go(openSchedules)}
				/>
				<ScheduleDialogHost projects={projects} daemons={daemons} daemonLabels={daemonLabels} />
				<AddProjectDialog
					open={addOpen}
					onOpenChange={setAddOpen}
					daemons={daemons}
					// Adding from a project's page offers its daemon first.
					preferredDaemonId={viewDaemonId}
					register={registerProject}
				/>
				<ArchiveChatHost />
				<NewChatHost
					projects={projects}
					settled={settled}
					currentProjectId={project?.id ?? null}
					daemonLabels={daemonLabels}
					onStarted={(projectId, id) => {
						refreshSessions();
						go(() => openSession(projectId, id));
					}}
					onOwnShortcut={mode === "code" ? undefined : goHome}
				/>
			</WindowFrame>
		</SidebarProvider>
	);
}
