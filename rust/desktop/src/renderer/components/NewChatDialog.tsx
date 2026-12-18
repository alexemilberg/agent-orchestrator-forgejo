import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { ChevronLeft, Folder } from "lucide-react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { ProjectSummary } from "../../shared/bridge";
import { anotherDialogOpen } from "../lib/dialogs";
import { matchScore, pickerOrder } from "../lib/palette";
import { isNewChatShortcut } from "../lib/shortcuts";
import { COMMAND_SURFACE, CommandList, type CommandItem } from "./CommandList";
import { NewChatComposer } from "./NewChatComposer";

// Open from anywhere: Ctrl+N (Cmd+N). Each opening starts again at the
// project list, unless a project is given (or there is only one).
interface Request {
	open: boolean;
	projectId?: string;
	seq: number;
}
let request: Request = { open: false, seq: 0 };
const listeners = new Set<() => void>();
function setRequest(next: Request) {
	request = next;
	listeners.forEach((l) => l());
}

export function openNewChat(options: { projectId?: string } = {}): void {
	setRequest({ open: true, ...options, seq: request.seq + 1 });
}

/** The project the last chat went to: listed right after the current one. */
let lastProjectId: string | null = null;

interface ProjectItem extends CommandItem {
	project: ProjectSummary;
}

/**
 * The new-chat dialog (Ctrl+N), in two steps: pick the project from a
 * searchable list (the Cmd+K surface), then write the first message in the
 * project page's composer. Mount once, in the main window.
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
	const [query, setQuery] = useState("");
	const [starting, setStarting] = useState(false);
	// The order is fixed when the dialog opens, so a project refresh does not move the rows.
	const [order, setOrder] = useState<ProjectSummary[]>([]);

	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (!isNewChatShortcut(e) || anotherDialogOpen()) return;
			e.preventDefault();
			openNewChat();
		};
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, []);

	useEffect(() => {
		if (!req.open) return;
		const list = pickerOrder(projects, currentProjectId, lastProjectId);
		setOrder(list);
		setQuery("");
		const asked = req.projectId && list.some((p) => p.id === req.projectId) ? req.projectId : null;
		setProjectId(asked ?? (list.length === 1 ? list[0].id : null));
		// Only on opening.
	}, [req.seq, req.open]);

	const project = projects.find((p) => p.id === projectId && !p.folderMissing);
	const items = useMemo<ProjectItem[]>(() => {
		const words = query.toLowerCase().split(/\s+/).filter(Boolean);
		return order
			.filter((p) => words.length === 0 || matchScore(p.name, [p.path], words) !== null)
			.map((p) => ({ id: p.id, label: p.name, icon: Folder, hint: p.id === currentProjectId ? "Current project" : p.path, project: p }));
	}, [order, query, currentProjectId]);

	const close = (open: boolean) => {
		// A chat being started finishes first, so it cannot land after the dialog has gone.
		if (!open && !starting) setRequest({ ...request, open: false });
	};

	return (
		<Dialog open={req.open} onOpenChange={close}>
			{project ? (
				<DialogContent
					key="write"
					showCloseButton={false}
					// Opened by keyboard many times a day: no animation (DESIGN.md).
					className="top-(--size-command-palette-top) max-w-xl translate-y-0 gap-3 p-3 data-[state=open]:animate-none data-[state=closed]:animate-none"
					onOpenAutoFocus={(e) => e.preventDefault()}
				>
					<div className="flex items-center gap-1">
						{order.length > 1 ? (
							<button
								type="button"
								aria-label="Choose another project"
								title="Choose another project"
								disabled={starting}
								onClick={() => {
									// Back to the whole list, not the search that led here.
									setQuery("");
									setProjectId(null);
								}}
								className="flex size-6 items-center justify-center rounded-(--radius-control) text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
							>
								<ChevronLeft aria-hidden size={16} />
							</button>
						) : null}
						<DialogTitle className="text-subtitle">New chat in {project.name}</DialogTitle>
					</div>
					<DialogDescription className="sr-only">Write the first message of the chat, and pick its agent and settings.</DialogDescription>
					<NewChatComposer
						key={`${req.seq}:${project.id}`}
						projectId={project.id}
						catalogKey={String(req.seq)}
						autoFocus
						onStarting={setStarting}
						onStarted={(sessionId) => {
							lastProjectId = project.id;
							setRequest({ ...request, open: false });
							onStarted(project.id, sessionId);
						}}
					/>
				</DialogContent>
			) : (
				<DialogContent key="pick" showCloseButton={false} className={COMMAND_SURFACE}>
					<DialogTitle className="sr-only">New chat: choose a project</DialogTitle>
					<DialogDescription className="sr-only">Pick the project the new chat works in.</DialogDescription>
					<CommandList
						items={items}
						query={query}
						onQueryChange={setQuery}
						onRun={(item) => setProjectId(item.project.id)}
						label="Projects"
						placeholder="New chat in which project?"
						empty={order.length === 0 ? "Add a project first: chats work in a project's folder." : "No project matches."}
						footer={<span className="flex-1">↑↓ to move · Enter to choose · Esc to close</span>}
					/>
				</DialogContent>
			)}
		</Dialog>
	);
}
