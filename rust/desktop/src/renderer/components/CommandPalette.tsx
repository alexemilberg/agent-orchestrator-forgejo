import { useEffect, useId, useMemo, useRef, useState } from "react";
import { CornerDownLeft, MessageSquarePlus, Search } from "lucide-react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { cn } from "@/lib/utils";
import type { ProjectSummary, SessionView } from "../../shared/bridge";
import { api } from "../lib/api";
import { paletteItems, type PaletteItem } from "../lib/palette";
import { isMac, isPaletteShortcut } from "../lib/shortcuts";
import { SessionGlyph, sessionTitle } from "./SessionStatus";

/** Ctrl+K: find a chat, or start one with what was typed as its first message. */
export function CommandPalette({
	projects,
	sessions,
	currentProjectId,
	onOpenSession,
	onOpenProject,
}: {
	projects: ProjectSummary[];
	sessions: SessionView[];
	currentProjectId: string | null;
	onOpenSession: (projectId: string, id: string) => void;
	onOpenProject: (id: string) => void;
}) {
	const [open, setOpen] = useState(false);
	const [query, setQuery] = useState("");
	const [active, setActive] = useState(0);
	const [starting, setStarting] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const listId = useId();
	const listRef = useRef<HTMLDivElement>(null);

	useEffect(() => {
		const onKeyDown = (e: KeyboardEvent) => {
			if (!isPaletteShortcut(e)) return;
			e.preventDefault();
			setOpen((o) => !o);
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, []);

	const changeOpen = (next: boolean) => {
		setOpen(next);
		if (!next) {
			setQuery("");
			setActive(0);
			setError(null);
		}
	};

	const items = useMemo(() => paletteItems(query, projects, sessions, currentProjectId, sessionTitle), [query, projects, sessions, currentProjectId]);
	const firstNew = items.findIndex((i) => i.kind === "new");
	const prompt = query.trim();

	useEffect(() => setActive(0), [query]);
	useEffect(() => {
		listRef.current?.querySelector(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" });
	}, [active]);

	const run = async (item: PaletteItem | undefined) => {
		if (!item || starting) return;
		if (item.kind === "chat") {
			changeOpen(false);
			onOpenSession(item.session.projectId, item.session.id);
			return;
		}
		if (!prompt) {
			changeOpen(false);
			onOpenProject(item.project.id);
			return;
		}
		setStarting(true);
		setError(null);
		const res = await api.createSession(item.project.id, prompt);
		setStarting(false);
		if (res.ok) {
			changeOpen(false);
			onOpenSession(item.project.id, res.data.session.id);
		} else {
			setError(res.error.message);
		}
	};

	const onKeyDown = (e: React.KeyboardEvent) => {
		if (e.nativeEvent.isComposing) return;
		if (e.key === "ArrowDown" || e.key === "ArrowUp") {
			e.preventDefault();
			const step = e.key === "ArrowDown" ? 1 : -1;
			setActive((a) => (items.length ? (a + step + items.length) % items.length : 0));
		} else if (e.key === "Enter") {
			e.preventDefault();
			// Ctrl/Cmd+Enter always starts a chat, in the first project offered.
			const mod = isMac ? e.metaKey : e.ctrlKey;
			void run(mod && firstNew >= 0 ? items[firstNew] : items[active]);
		}
	};

	return (
		<Dialog open={open} onOpenChange={changeOpen}>
			<DialogContent
				showCloseButton={false}
				className="top-[18%] max-w-xl translate-y-0 gap-0 overflow-hidden p-0"
				onKeyDown={onKeyDown}
			>
				<DialogTitle className="sr-only">Find or start a chat</DialogTitle>
				<DialogDescription className="sr-only">Type to search chats, or write a first message to start a new one.</DialogDescription>
				<div className="flex items-center gap-2 border-b border-border px-3">
					<Search aria-hidden size={14} className="shrink-0 text-muted-foreground" />
					<input
						autoFocus
						value={query}
						onChange={(e) => setQuery(e.target.value)}
						disabled={starting}
						role="combobox"
						aria-expanded
						aria-controls={listId}
						aria-activedescendant={items.length ? `${listId}-${active}` : undefined}
						placeholder="Search chats or describe a new one…"
						className="h-11 min-w-0 flex-1 bg-transparent text-body text-foreground outline-none placeholder:text-passive"
					/>
				</div>
				<div ref={listRef} id={listId} role="listbox" aria-label="Results" className="max-h-[min(24rem,60vh)] overflow-y-auto p-1.5">
					{items.map((item, i) => {
						const header =
							i === 0 && item.kind === "chat" ? (query.trim() ? "Chats" : "Recent chats") : i === firstNew ? "New chat" : null;
						return (
							<div key={item.kind === "chat" ? item.session.id : `new:${item.project.id}`}>
								{header ? <div className="px-2 pt-2 pb-1 text-caption text-muted-foreground">{header}</div> : null}
								<div
									id={`${listId}-${i}`}
									data-index={i}
									role="option"
									aria-selected={i === active}
									onMouseMove={() => setActive(i)}
									onClick={() => void run(item)}
									className={cn(
										"flex h-8 cursor-default items-center gap-2.5 rounded-md px-2 text-control",
										i === active && "bg-interactive-hover",
									)}
								>
									{item.kind === "chat" ? (
										<>
											<SessionGlyph session={item.session} />
											<span className="min-w-0 flex-1 truncate">{sessionTitle(item.session)}</span>
											<span className="shrink-0 truncate text-caption text-muted-foreground">
												{item.project?.name}
												{item.session.isTerminated ? " · Ended" : ""}
											</span>
										</>
									) : (
										<>
											<MessageSquarePlus aria-hidden size={12} className="shrink-0 text-muted-foreground" />
											<span className="min-w-0 flex-1 truncate">
												{prompt ? (
													<>
														Start <span className="text-foreground">“{prompt}”</span>
														<span className="text-muted-foreground"> in {item.project.name}</span>
													</>
												) : (
													<>New chat in {item.project.name}</>
												)}
											</span>
										</>
									)}
									{i === active ? <CornerDownLeft aria-hidden size={12} className="shrink-0 text-muted-foreground" /> : null}
								</div>
							</div>
						);
					})}
					{items.length === 0 ? <p className="m-0 px-2 py-3 text-label text-muted-foreground">Add a project to start chatting.</p> : null}
				</div>
				<div className="flex items-center gap-3 border-t border-border px-3 py-1.5 text-caption text-muted-foreground">
					{error ? (
						<span role="alert" className="min-w-0 flex-1 truncate text-destructive">
							{error}
						</span>
					) : starting ? (
						<span role="status" className="flex-1">
							Starting the chat…
						</span>
					) : (
						<span className="flex-1">↑↓ to move · Enter to open · {isMac ? "⌘" : "Ctrl+"}Enter to start a new chat</span>
					)}
				</div>
			</DialogContent>
		</Dialog>
	);
}
