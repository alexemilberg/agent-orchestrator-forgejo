import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { api } from "../lib/api";
import { chatClosed } from "../lib/closed-chats";

/**
 * Asks before ending a chat, then ends it. The daemon's session event
 * refreshes every list that shows the chat, so callers need not.
 */
export function EndChatDialog({ sessionId, title, open, onOpenChange }: { sessionId: string; title: string; open: boolean; onOpenChange: (open: boolean) => void }) {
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
		}
		else setError(res.error.message);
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
					<DialogTitle className="text-subtitle">End “{title}”?</DialogTitle>
					<DialogDescription className="text-body">
						The agent stops, along with anything it is doing. The conversation stays here, but you cannot send to it again.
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
					<Button variant="destructive" size="sm" onClick={() => void end()} disabled={ending}>
						{ending ? "Ending…" : "End chat"}
					</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
