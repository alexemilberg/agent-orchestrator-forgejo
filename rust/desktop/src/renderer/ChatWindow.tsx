import { useEffect } from "react";
import { LoaderCircle } from "lucide-react";
import type { ChatWindowTarget } from "../shared/chat-window";
import { daemonOf } from "../shared/daemon-ids";
import { getBridge } from "./bridge";
import { useDaemonState, useSessions } from "./hooks";
import { ChatPage } from "./components/ChatPage";
import { statusLabel, StatusGlyph } from "./components/DaemonPanel";
import { Page } from "./components/PageLayout";
import { sessionTitle } from "./components/SessionStatus";
import { NO_SIDEBAR, SidebarProvider } from "./components/SidebarToggle";
import { WindowFrame } from "./components/WindowFrame";

/**
 * One chat in a window of its own: the same frame and chat page as the main
 * window, without the project sidebar. It follows the chat's daemon like the
 * main window does, so both stay live when the same chat is open in each.
 * The ids are qualified (`<daemonId>:<id>`).
 */
export function ChatWindow({ projectId, sessionId }: ChatWindowTarget) {
	const daemon = useDaemonState(daemonOf(projectId));
	const { sessions, loaded } = useSessions(projectId, daemon);
	const session = sessions.find((s) => s.id === sessionId);
	const title = session ? sessionTitle(session) : null;

	// The taskbar and window switcher name the chat.
	useEffect(() => {
		document.title = title ? `${title} · orc` : "orc";
	}, [title]);

	// Its notification goes once this window is focused.
	useEffect(() => void getBridge().setShownChat(sessionId), [sessionId]);

	let page;
	if (session) {
		page = <ChatPage key={session.id} session={session} daemon={daemon} />;
	} else if (daemon.phase !== "ready") {
		page = (
			<Page title="Chat">
				<div role="status" className="flex items-center gap-2 text-label text-muted-foreground">
					<StatusGlyph state={daemon} />
					{statusLabel(daemon)}
				</div>
			</Page>
		);
	} else if (loaded) {
		page = (
			<Page title="Chat">
				<p className="m-0 text-body text-muted-foreground">This chat is not available. Its project may have been removed.</p>
			</Page>
		);
	} else {
		page = (
			<Page title="Chat">
				<div role="status" className="flex items-center gap-2 text-label text-muted-foreground">
					<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
					Opening the chat
				</div>
			</Page>
		);
	}

	return (
		<SidebarProvider value={NO_SIDEBAR}>
			<WindowFrame>
				<div className="flex h-full min-h-0">
					<main className="flex min-w-0 flex-1 flex-col">{page}</main>
				</div>
			</WindowFrame>
		</SidebarProvider>
	);
}
