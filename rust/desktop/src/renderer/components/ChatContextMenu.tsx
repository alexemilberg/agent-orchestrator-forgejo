import { useState, type ReactNode } from "react";
import { AppWindow, CircleCheck, CircleStop, RotateCcw } from "lucide-react";
import type { SessionView } from "../../shared/bridge";
import { getBridge } from "../bridge";
import { api } from "../lib/api";
import { chatClosed } from "../lib/closed-chats";
import { EndChatDialog } from "./EndChat";
import { sessionTitle } from "./SessionStatus";
import { actionMenuDestructiveItemClass, ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuSeparator, ContextMenuTrigger } from "./ui/context-menu";

/** Opens a chat in a window of its own: the chat page without the sidebar. */
export function openChatInNewWindow(session: Pick<SessionView, "id" | "projectId">): void {
	void getBridge().openChatWindow({ projectId: session.projectId, sessionId: session.id });
}

/**
 * Marks a chat done, or reopens it. The daemon's session event refreshes
 * every list that shows the chat, so callers need not.
 */
export async function setChatDone(session: Pick<SessionView, "id">, done: boolean): Promise<void> {
	const res = await api.setDone(session.id, done);
	if (res.ok && done) chatClosed(session.id);
	if (!res.ok) console.warn(`Could not ${done ? "mark the chat done" : "reopen the chat"}: ${res.error.message}`);
}

/**
 * The right-click menu on a chat row: open it in a new window, mark it done
 * or reopen it, or end it. `children` is the row; it must be a single
 * element that takes a ref.
 */
export function ChatContextMenu({ session, children }: { session: SessionView; children: ReactNode }) {
	const [ending, setEnding] = useState(false);
	const title = sessionTitle(session);
	return (
		<>
			<ContextMenu>
				<ContextMenuTrigger asChild>{children}</ContextMenuTrigger>
				<ContextMenuContent aria-label={`${title} actions`}>
					<ContextMenuItem onSelect={() => openChatInNewWindow(session)}>
						<AppWindow aria-hidden />
						Open in new window
					</ContextMenuItem>
					{!session.isTerminated ? (
						<>
							{session.doneAt ? (
								<ContextMenuItem onSelect={() => void setChatDone(session, false)}>
									<RotateCcw aria-hidden />
									Reopen
								</ContextMenuItem>
							) : (
								<ContextMenuItem onSelect={() => void setChatDone(session, true)}>
									<CircleCheck aria-hidden />
									Mark as done
								</ContextMenuItem>
							)}
							<ContextMenuSeparator />
							<ContextMenuItem className={actionMenuDestructiveItemClass} onSelect={() => setEnding(true)}>
								<CircleStop aria-hidden />
								End chat
							</ContextMenuItem>
						</>
					) : null}
				</ContextMenuContent>
			</ContextMenu>
			{ending ? <EndChatDialog sessionId={session.id} title={title} open onOpenChange={(open) => !open && setEnding(false)} /> : null}
		</>
	);
}
