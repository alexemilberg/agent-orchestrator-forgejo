import { useState, useSyncExternalStore } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import type { SessionView } from "../../shared/bridge";
import { api } from "../lib/api";
import { chatClosed } from "../lib/closed-chats";
import { sessionTitle } from "./SessionStatus";
import { isPlainChat } from "../lib/app-mode";

/**
 * Marks a chat done (`true`) at once, or takes that back. Nothing stops yet:
 * the daemon ends the chat and cleans up its worktree 12 hours later, and a
 * message before then keeps it open. The daemon's session event refreshes
 * every list that shows the chat, so callers need not.
 */
export async function setChatFinished(session: Pick<SessionView, "id">, finished: boolean): Promise<void> {
	const res = await api.setFinished(session.id, finished);
	if (res.ok && finished) chatClosed(session.id);
	if (!res.ok) console.warn(`Could not ${finished ? "mark the chat done" : "undo done"}: ${res.error.message}`);
}

/**
 * For a chat marked done that should not wait: asks, then ends it now (the
 * agent stops) and cleans up its worktree. Uncommitted changes keep the
 * worktree, and a branch with commits is kept.
 */
export function EndChatDialog({
	sessionId,
	title,
	plain = false,
	open,
	onOpenChange,
}: {
	sessionId: string;
	title: string;
	/** A plain chat: it has no worktree or branch to clean up. */
	plain?: boolean;
	open: boolean;
	onOpenChange: (open: boolean) => void;
}) {
	const [ending, setEnding] = useState(false);
	const [error, setError] = useState<string | null>(null);

	const end = async () => {
		setEnding(true);
		setError(null);
		const res = await api.endSession(sessionId);
		setEnding(false);
		if (res.ok) {
			onOpenChange(false);
			chatClosed(sessionId);
		} else setError(res.error.message);
	};

	return (
		<Dialog
			open={open}
			onOpenChange={(next) => {
				onOpenChange(next);
				if (!next) setError(null);
			}}
		>
			<DialogContent className="max-w-md" showCloseButton={false}>
				<DialogHeader>
					<DialogTitle className="text-subtitle">End “{title}” now?</DialogTitle>
					<DialogDescription className="text-body">
						{plain
							? "It would end on its own later. Now, Claude stops. The conversation stays here, but you cannot send to it again."
							: "It would end on its own later. Now, the agent stops and the chat's worktree is removed. A worktree with uncommitted changes is kept, and so is a branch with commits. The conversation stays here, but you cannot send to it again."}
					</DialogDescription>
				</DialogHeader>
				{error ? (
					<p role="alert" className="m-0 text-label text-destructive">
						{error}
					</p>
				) : null}
				<DialogFooter className="flex-row justify-end">
					<DialogClose asChild>
						<Button variant="secondary" size="sm" disabled={ending}>
							Cancel
						</Button>
					</DialogClose>
					<Button size="sm" onClick={() => void end()} disabled={ending}>
						{ending ? "Ending…" : "End now"}
					</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}

/**
 * Unarchives a chat at once; archiving asks first (see ArchiveChatHost).
 * Archiving is the daemon's "done" label: the chat leaves the sidebar, and
 * nothing else changes.
 */
export async function unarchiveChat(session: Pick<SessionView, "id">): Promise<void> {
	const res = await api.setDone(session.id, false);
	if (!res.ok) console.warn(`Could not unarchive the chat: ${res.error.message}`);
}

// The archive confirmation, opened from any chat row, menu or Ctrl+K; mounted once (ArchiveChatHost).
let archiving: Pick<SessionView, "id" | "displayName" | "workspace"> | null = null;
const listeners = new Set<() => void>();
function setArchiving(next: typeof archiving) {
	archiving = next;
	listeners.forEach((l) => l());
}

/** Asks whether to archive the chat, and archives it if so. */
export function archiveChat(session: Pick<SessionView, "id" | "displayName" | "workspace">): void {
	setArchiving(session);
}

/** The archive confirmation. Mount once per window. */
export function ArchiveChatHost() {
	const session = useSyncExternalStore(
		(l) => {
			listeners.add(l);
			return () => listeners.delete(l);
		},
		() => archiving,
	);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | null>(null);
	// Kept while the dialog animates out.
	const [shown, setShown] = useState(session);
	if (session && session !== shown) setShown(session);

	const close = () => {
		if (busy) return;
		setArchiving(null);
		setError(null);
	};
	const archive = async () => {
		if (!session) return;
		setBusy(true);
		setError(null);
		// The daemon calls off a scheduled end in the same step: archived and done are exclusive.
		const res = await api.setDone(session.id, true);
		setBusy(false);
		if (res.ok) {
			setArchiving(null);
			chatClosed(session.id);
		} else setError(res.error.message);
	};

	return (
		<Dialog open={session !== null} onOpenChange={(next) => !next && close()}>
			<DialogContent className="max-w-md" showCloseButton={false}>
				<DialogHeader>
					<DialogTitle className="text-subtitle">Archive “{shown ? sessionTitle({ id: shown.id, displayName: shown.displayName }) : ""}”?</DialogTitle>
					<DialogDescription className="text-body">
						{shown && isPlainChat(shown)
							? "The chat leaves the sidebar, and Claude is not stopped. A message brings it back. To have it end, mark it done instead."
							: "The chat leaves the sidebar, but nothing is cleaned up: its worktree, branch and changes stay as they are, and the agent is not stopped. A message brings it back. To have it end and its worktree removed, mark it done instead."}
					</DialogDescription>
				</DialogHeader>
				{error ? (
					<p role="alert" className="m-0 text-label text-destructive">
						{error}
					</p>
				) : null}
				<DialogFooter className="flex-row justify-end">
					<Button variant="secondary" size="sm" disabled={busy} onClick={close}>
						Cancel
					</Button>
					<Button size="sm" onClick={() => void archive()} disabled={busy}>
						{busy ? "Archiving…" : "Archive"}
					</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
