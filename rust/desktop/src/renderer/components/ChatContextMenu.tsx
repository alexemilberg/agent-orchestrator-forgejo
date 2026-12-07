import { useState, type ReactNode } from "react";
import { AppWindow, CircleStop } from "lucide-react";
import type { SessionView } from "../../shared/bridge";
import { getBridge } from "../bridge";
import { EndChatDialog } from "./EndChat";
import { sessionTitle } from "./SessionStatus";
import { actionMenuDestructiveItemClass, ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuSeparator, ContextMenuTrigger } from "./ui/context-menu";

/** Opens a chat in a window of its own: the chat page without the sidebar. */
export function openChatInNewWindow(session: Pick<SessionView, "id" | "projectId">): void {
	void getBridge().openChatWindow({ projectId: session.projectId, sessionId: session.id });
}

/**
 * The right-click menu on a chat row: open it in a new window, or end it.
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
					<ContextMenuItem onSelect={() => openChatInNewWindow(session)}>
						<AppWindow aria-hidden />
						Open in new window
					</ContextMenuItem>
					{!session.isTerminated ? (
						<>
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
