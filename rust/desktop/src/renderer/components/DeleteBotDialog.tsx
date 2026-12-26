import { useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { api } from "../lib/api";
import type { Bot } from "../lib/bots";

/** Asks before a bot is deleted; open while `bot` is set. */
export function DeleteBotDialog({ bot, onClose }: { bot: Bot | null; onClose: () => void }) {
	const [deleting, setDeleting] = useState(false);
	const [error, setError] = useState<string | null>(null);
	// Its name stays while the dialog closes.
	const last = useRef(bot);
	if (bot) last.current = bot;

	const close = () => {
		setError(null);
		onClose();
	};
	const remove = async () => {
		if (!bot) return;
		setDeleting(true);
		setError(null);
		const res = await api.deleteBot(bot.id);
		setDeleting(false);
		if (res.ok) close();
		else setError(res.error.message);
	};

	return (
		<Dialog open={bot !== null} onOpenChange={(open) => (open ? undefined : close())}>
			<DialogContent className="max-w-md" showCloseButton={false}>
				<DialogHeader>
					<DialogTitle className="text-subtitle">Delete {last.current?.name}?</DialogTitle>
					<DialogDescription className="text-body">Its tasks stop, and its conversation and the files it made are gone. This can't be undone. Claude Code keeps its own log of the conversation, which it clears after a while.</DialogDescription>
				</DialogHeader>
				{error ? (
					<p role="alert" className="m-0 text-label text-destructive">
						{error}
					</p>
				) : null}
				<DialogFooter className="flex-row justify-end">
					<DialogClose asChild>
						<Button variant="ghost">Cancel</Button>
					</DialogClose>
					<Button variant="destructive" onClick={() => void remove()} disabled={deleting}>
						{deleting ? "Deleting…" : "Delete bot"}
					</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
