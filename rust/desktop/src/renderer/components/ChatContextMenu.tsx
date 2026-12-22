import { useState, type ReactNode } from "react";
import { AppWindow, Archive, ArchiveArrowUp, CalendarPlus, CircleCheck, CircleStop, Undo2 } from "lucide-react";
import type { SessionView } from "../../shared/bridge";
import { getBridge } from "../bridge";
import { archiveChat, EndChatDialog, setChatFinished, unarchiveChat } from "./EndChat";
import { openScheduleDialog } from "./ScheduleDialog";
import { sessionTitle } from "./SessionStatus";
import { isPlainChat } from "../lib/app-mode";
import { actionMenuDestructiveItemClass, ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuSeparator, ContextMenuTrigger } from "./ui/context-menu";

/** Opens a chat in a window of its own: the chat page without the sidebar. */
export function openChatInNewWindow(session: Pick<SessionView, "id" | "projectId">): void {
	void getBridge().openChatWindow({ projectId: session.projectId, sessionId: session.id });
}

/**
 * The right-click menu on a chat row: open it in a new window, archive or
 * unarchive it, or mark it done (the daemon ends it and removes its worktree
 * 12 hours later). A chat marked done offers Undo done and End now instead.
 * `children` is the row; it must be a single element that takes a ref.
 */
export function ChatContextMenu({ session, children }: { session: SessionView; children: ReactNode }) {
	const [ending, setEnding] = useState(false);
	const title = sessionTitle(session);
	return (
		<>
			<ContextMenu>
				<ContextMenuTrigger asChild>{children}</ContextMenuTrigger>
				<ContextMenuContent aria-label={`${title} actions`}>
					{/* The chat window finds its chat through the project; a plain chat has none (yet). */}
					{isPlainChat(session) ? null : (
						<ContextMenuItem onSelect={() => openChatInNewWindow(session)}>
							<AppWindow aria-hidden />
							Open in new window
						</ContextMenuItem>
					)}
					{/* Schedules start chats in projects; plain chats cannot be scheduled yet. */}
					{session.isTerminated || isPlainChat(session) ? null : (
						<ContextMenuItem onSelect={() => openScheduleDialog({ session })}>
							<CalendarPlus aria-hidden />
							Schedule a follow-up…
						</ContextMenuItem>
					)}
					{session.isTerminated ? null : session.endsAt ? (
						// Marked done: take it back, or end it without waiting.
						<>
							<ContextMenuItem onSelect={() => void setChatFinished(session, false)}>
								<Undo2 aria-hidden />
								Undo done
							</ContextMenuItem>
							<ContextMenuSeparator />
							<ContextMenuItem className={actionMenuDestructiveItemClass} onSelect={() => setEnding(true)}>
								<CircleStop aria-hidden />
								End now…
							</ContextMenuItem>
						</>
					) : (
						<>
							{session.doneAt ? (
								<ContextMenuItem onSelect={() => void unarchiveChat(session)}>
									<ArchiveArrowUp aria-hidden />
									Unarchive
								</ContextMenuItem>
							) : (
								<ContextMenuItem onSelect={() => archiveChat(session)}>
									<Archive aria-hidden />
									Archive…
								</ContextMenuItem>
							)}
							<ContextMenuSeparator />
							<ContextMenuItem onSelect={() => void setChatFinished(session, true)}>
								<CircleCheck aria-hidden />
								Mark as done
							</ContextMenuItem>
						</>
					)}
				</ContextMenuContent>
			</ContextMenu>
			{ending ? <EndChatDialog sessionId={session.id} title={title} plain={isPlainChat(session)} open onOpenChange={(open) => !open && setEnding(false)} /> : null}
		</>
	);
}
