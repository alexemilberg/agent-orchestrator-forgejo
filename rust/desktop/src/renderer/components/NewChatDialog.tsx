import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { ChevronLeft, Folder } from "lucide-react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { cn } from "@/lib/utils";
import type { ProjectSummary } from "../../shared/bridge";
import { daemonOf } from "../../shared/daemon-ids";
import { getBridge } from "../bridge";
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
	/** The first message, written already (an idea from the board). */
	prompt?: string;
	/** Called instead of opening the chat once it starts (the board stays on screen). */
	onStarted?: (projectId: string, sessionId: string) => void;
	seq: number;
}
let request: Request = { open: false, seq: 0 };
const listeners = new Set<() => void>();
function setRequest(next: Request) {
	request = next;
	listeners.forEach((l) => l());
}

export function openNewChat(options: Pick<Request, "projectId" | "prompt" | "onStarted"> = {}): void {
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
	settled,
	currentProjectId,
	daemonLabels,
	onStarted,
	onOwnShortcut,
}: {
	projects: ProjectSummary[];
	/** Every daemon has started (or failed to) and its projects are in. */
	settled: boolean;
	currentProjectId: string | null;
	/** Each daemon's name, when there are several: the chat runs on its project's daemon. */
	daemonLabels?: ReadonlyMap<string, string>;
	onStarted: (projectId: string, sessionId: string) => void;
	/** Set in chat and bots mode: Ctrl+N opens the page for a new plain chat or bot instead (no project to pick). */
	onOwnShortcut?: () => void;
}) {
	const ownShortcut = useRef(onOwnShortcut);
	ownShortcut.current = onOwnShortcut;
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
			if (ownShortcut.current) ownShortcut.current();
			else openNewChat();
		};
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, []);

	// The tray's "New chat" does what the shortcut does. Asked for once the
	// projects are in, as the dialog lists the ones there are when it opens.
	// With another dialog open (Settings, left open when the window went to the
	// tray) it waits for that one to close, so nothing typed there is lost.
	useEffect(() => {
		if (!settled) return;
		const bridge = getBridge();
		const closed = new MutationObserver(() => {
			if (!anotherDialogOpen()) take();
		});
		const take = () => {
			if (!request.open && anotherDialogOpen()) {
				// Dialogs are portals, straight under the body.
				closed.observe(document.body, { childList: true });
				return;
			}
			closed.disconnect();
			void bridge.takeNewChat().then(
				(asked) => {
					if (!asked || request.open) return;
					if (ownShortcut.current) ownShortcut.current();
					else openNewChat();
				},
				() => {},
			);
		};
		take();
		const unsubscribe = bridge.onNewChat(take);
		return () => {
			unsubscribe();
			closed.disconnect();
		};
	}, [settled]);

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
			.filter((p) => words.length === 0 || matchScore(p.name, [p.path, daemonLabels?.get(daemonOf(p.id)) ?? ""], words) !== null)
			.map((p) => {
				const where = daemonLabels?.get(daemonOf(p.id));
				const hint = p.id === currentProjectId ? "Current project" : p.path;
				return { id: p.id, label: p.name, icon: Folder, hint: where ? `${where} · ${hint}` : hint, project: p };
			});
	}, [order, query, currentProjectId, daemonLabels]);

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
					// The same surface as the project list and Cmd+K. Not clipped, so the slash menu can hang below.
					className={cn(COMMAND_SURFACE, "overflow-visible")}
					onOpenAutoFocus={(e) => e.preventDefault()}
				>
					{/* Where the search field sits in the list: the step's title, with the way back to the list. */}
					<div className="flex h-12 items-center gap-2.5 border-b border-border px-(--size-command-pad-x)">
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
								className="-ml-1 flex size-6 shrink-0 items-center justify-center rounded-(--radius-command-item) text-(--color-text-command-muted) outline-none hover:bg-(--color-bg-command-item-active) hover:text-(--color-text-command-item) focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
							>
								<ChevronLeft aria-hidden size={16} />
							</button>
						) : (
							<Folder aria-hidden size={16} className="shrink-0 text-(--color-text-command-muted)" />
						)}
						<DialogTitle className="min-w-0 truncate text-(length:--font-size-command-input) font-normal text-(--color-text-command-item)">
							New chat in <span className="font-medium">{project.name}</span>
							{daemonLabels?.get(daemonOf(project.id)) ? <span className="text-(--color-text-command-muted)"> on {daemonLabels.get(daemonOf(project.id))}</span> : null}
						</DialogTitle>
					</div>
					<DialogDescription className="sr-only">Write the first message of the chat, and pick its agent and settings.</DialogDescription>
					<NewChatComposer
						key={`${req.seq}:${project.id}`}
						projectId={project.id}
						catalogKey={String(req.seq)}
						initialPrompt={req.prompt}
						autoFocus
						variant="command"
						onStarting={setStarting}
						onStarted={(sessionId) => {
							lastProjectId = project.id;
							setRequest({ ...request, open: false });
							(req.onStarted ?? onStarted)(project.id, sessionId);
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
