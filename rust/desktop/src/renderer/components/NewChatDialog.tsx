import { useEffect, useState, useSyncExternalStore } from "react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Select } from "@/components/ui/select";
import type { ProjectSummary } from "../../shared/bridge";
import { anotherDialogOpen } from "../lib/dialogs";
import { isNewChatShortcut } from "../lib/shortcuts";
import { NewChatComposer } from "./NewChatComposer";

// Open from anywhere: Ctrl+N (Cmd+N), or the command palette. Each opening
// gets a fresh composer, filled in with `prompt` when one is given.
interface Request {
	open: boolean;
	projectId?: string;
	prompt?: string;
	seq: number;
}
let request: Request = { open: false, seq: 0 };
const listeners = new Set<() => void>();
function setRequest(next: Request) {
	request = next;
	listeners.forEach((l) => l());
}

export function openNewChat(options: { projectId?: string; prompt?: string } = {}): void {
	setRequest({ open: true, ...options, seq: request.seq + 1 });
}

/** The project a new chat goes to last time, offered first when the current page has none. */
let lastProjectId: string | null = null;

/**
 * The new-chat dialog (Ctrl+N): the project page's composer, with a project
 * picker. Mount once, in the main window.
 */
export function NewChatHost({
	projects,
	currentProjectId,
	onStarted,
}: {
	projects: ProjectSummary[];
	currentProjectId: string | null;
	onStarted: (projectId: string, sessionId: string) => void;
}) {
	const req = useSyncExternalStore(
		(l) => {
			listeners.add(l);
			return () => listeners.delete(l);
		},
		() => request,
	);
	const [projectId, setProjectId] = useState<string | null>(null);
	const [starting, setStarting] = useState(false);
	const startable = projects.filter((p) => !p.folderMissing);

	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (!isNewChatShortcut(e) || anotherDialogOpen()) return;
			e.preventDefault();
			openNewChat();
		};
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, []);

	// Each opening picks the project: the one asked for, else the page's, else the last used.
	useEffect(() => {
		if (!req.open) return;
		const ok = (id: string | null | undefined) => (id && startable.some((p) => p.id === id) ? id : null);
		setProjectId(ok(req.projectId) ?? ok(currentProjectId) ?? ok(lastProjectId) ?? startable[0]?.id ?? null);
		// Only on opening: a project list refresh must not move the picker.
	}, [req.seq, req.open]);

	const close = (open: boolean) => {
		// A chat being started finishes first, so it cannot land after the dialog has gone.
		if (!open && !starting) setRequest({ ...request, open: false });
	};

	return (
		<Dialog open={req.open} onOpenChange={close}>
			<DialogContent
				showCloseButton={false}
				// Opened by keyboard many times a day: no animation (DESIGN.md).
				className="top-[18%] max-w-xl translate-y-0 gap-3 p-3 data-[state=open]:animate-none data-[state=closed]:animate-none"
				onOpenAutoFocus={(e) => e.preventDefault()}
			>
				<div className="flex items-center justify-between gap-3">
					<DialogTitle className="text-subtitle">New chat</DialogTitle>
					{startable.length > 0 ? (
						<Select
							label="Project"
							value={projectId}
							disabled={starting}
							options={startable.map((p) => ({ value: p.id, label: p.name }))}
							onValueChange={setProjectId}
						/>
					) : null}
				</div>
				<DialogDescription className="sr-only">Write the first message of a new chat, and pick its project and agent.</DialogDescription>
				{projectId ? (
					<NewChatComposer
						// A fresh composer per opening; switching project keeps what was typed.
						key={req.seq}
						projectId={projectId}
						catalogKey={String(req.seq)}
						initialPrompt={req.prompt}
						autoFocus
						onStarting={setStarting}
						onStarted={(sessionId) => {
							lastProjectId = projectId;
							setRequest({ ...request, open: false });
							onStarted(projectId, sessionId);
						}}
					/>
				) : (
					<p className="m-0 text-label text-muted-foreground">Add a project first: chats work in a project's folder.</p>
				)}
			</DialogContent>
		</Dialog>
	);
}
