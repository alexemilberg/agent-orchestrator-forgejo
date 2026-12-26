import { useState } from "react";
import { ChevronRight, LoaderCircle, MailOpen, Pencil, Pin, PinOff, Plus, Search, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { actionMenuDestructiveItemClass, ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuSeparator, ContextMenuTrigger } from "@/components/ui/context-menu";
import { Input } from "@/components/ui/input";
import { Pressable } from "@/components/ui/pressable";
import { ScrollArea } from "@/components/ui/scroll-area";
import { cn } from "@/lib/utils";
import { daemonOf } from "../../shared/daemon-ids";
import type { BotsState } from "../hooks";
import { api } from "../lib/api";
import { botLook, botPreview, botRowTime, botSections, botStatus, selectBot, type Bot } from "../lib/bots";
import { BotAvatar } from "./BotAvatar";
import { DeleteBotDialog } from "./DeleteBotDialog";
import { EditBotDialog } from "./EditBotDialog";
import { HostIcon } from "./HostIcon";

/** Bots mode's part of the sidebar: search and the bots in their sections. */
export function BotsSidebar({ list, shown, daemonLabels }: { list: BotsState; /** The bot on screen; null while the new-bot page shows. */ shown: Bot | null; daemonLabels?: ReadonlyMap<string, string> }) {
	const { bots } = list;
	const [query, setQuery] = useState("");
	const [closed, setClosed] = useState<ReadonlySet<string>>(new Set());
	const [deleting, setDeleting] = useState<Bot | null>(null);
	const [editing, setEditing] = useState<Bot | null>(null);
	const searching = query.trim() !== "";
	const sections = botSections(bots, query);
	const toggle = (title: string) =>
		setClosed((current) => {
			const next = new Set(current);
			if (!next.delete(title)) next.add(title);
			return next;
		});

	return (
		<>
			<div className="flex shrink-0 items-center gap-1 px-1.5 pb-1">
				<div className="relative min-w-0 flex-1">
					<Search aria-hidden size={14} className="pointer-events-none absolute top-1/2 left-2 -translate-y-1/2 text-passive" />
					<Input
						type="search"
						aria-label="Search bots"
						placeholder="Search bots"
						value={query}
						onChange={(e) => setQuery(e.target.value)}
						onKeyDown={(e) => {
							if (e.key === "Escape") setQuery("");
						}}
						className="h-7 pr-2 pl-7 text-control"
					/>
				</div>
				<Button variant="quiet" size="icon-sm" aria-label="New bot" title="New bot" aria-pressed={list.loaded && shown === null} onClick={() => selectBot(null)}>
					<Plus />
				</Button>
			</div>

			<ScrollArea className="min-h-0 flex-1">
				<nav aria-label="Bots" className="flex flex-col gap-1 px-1.5 pb-2">
					{sections.length === 0 && list.loaded ? <p className="m-0 px-1.5 py-1 text-caption text-passive">{searching ? "No bots found" : "No bots yet"}</p> : null}
					{sections.map((section) => {
						// A search shows what it found, also in a closed section.
						const open = searching || !closed.has(section.title);
						return (
							<section key={section.title} aria-label={section.title}>
								<Pressable
									aria-expanded={open}
									disabled={searching}
									onClick={() => toggle(section.title)}
									className="group/section flex h-7 w-full items-center gap-1 rounded-md px-1.5 text-caption text-muted-foreground hover:text-foreground disabled:opacity-100"
								>
									<span className="truncate">{section.title}</span>
									<ChevronRight
										aria-hidden
										size={12}
										className={cn(
											"shrink-0 text-passive transition-[rotate] duration-normal ease-out motion-reduce:transition-none",
											open ? "rotate-90 opacity-0 group-hover/section:opacity-100 group-focus-visible/section:opacity-100" : "",
											searching && "invisible",
										)}
									/>
									{open ? null : <span className="ml-auto text-passive tabular-nums">{section.bots.length}</span>}
								</Pressable>
								{open ? (
									<ul className="m-0 flex list-none flex-col gap-0.5 p-0">
										{section.bots.map((bot) => (
											<BotRow key={bot.id} bot={bot} current={bot.id === shown?.id} host={daemonLabels?.get(daemonOf(bot.id))} onEdit={() => setEditing(bot)} onDelete={() => setDeleting(bot)} />
										))}
									</ul>
								) : null}
							</section>
						);
					})}
				</nav>
			</ScrollArea>

			<EditBotDialog bot={editing} onClose={() => setEditing(null)} />
			<DeleteBotDialog bot={deleting} onClose={() => setDeleting(null)} />
		</>
	);
}

const STATUS_TEXT = { idle: "", working: ", working", waiting: ", waiting for you" } as const;

/** Changes a bot from its menu; the daemon's event brings the list up to date. */
async function change(bot: Bot, changes: Parameters<typeof api.updateBot>[1]): Promise<void> {
	const res = await api.updateBot(bot.id, changes);
	if (!res.ok) console.warn(`Could not change the bot: ${res.error.message}`);
}

function BotRow({ bot, current, host, onEdit, onDelete }: { bot: Bot; current: boolean; /** Its computer's name, when there are several. */ host?: string; onEdit: () => void; onDelete: () => void }) {
	const status = botStatus(bot);
	// The bot on screen is being read.
	const unread = bot.unread && !current;
	const tasks = `${bot.runningTasks} ${bot.runningTasks === 1 ? "task" : "tasks"} running`;
	return (
		<ContextMenu>
			<ContextMenuTrigger asChild>
				<li>
					<Pressable
						aria-current={current ? "page" : undefined}
						aria-label={`${bot.name}${STATUS_TEXT[status]}${bot.runningTasks ? `, ${tasks}` : ""}${unread ? ", unread" : ""}`}
						title={bot.role ? `${bot.name} (${bot.role})` : bot.name}
						onClick={() => selectBot(bot.id)}
						className={cn("flex h-12 w-full items-center gap-2.5 rounded-md px-1.5", current ? "bg-interactive-active" : "hover:bg-interactive-hover")}
					>
						<BotAvatar look={botLook(bot)} size={32} status={status} />
						<span className="flex min-w-0 flex-1 flex-col">
							<span className="flex items-baseline gap-2">
								<span className={cn("min-w-0 flex-1 truncate text-control text-foreground", unread ? "font-semibold" : "font-medium")}>{bot.name}</span>
								{host ? <HostIcon id={bot.id} name={host} className="self-center text-passive" /> : null}
								{bot.lastMessage ? <span className="shrink-0 text-caption text-passive tabular-nums">{botRowTime(Date.parse(bot.lastMessage.createdAt))}</span> : null}
							</span>
							<span className="flex items-center gap-2">
								<span className={cn("min-w-0 flex-1 truncate text-label", status === "working" ? "text-status-working" : "text-muted-foreground")}>{botPreview(bot)}</span>
								{bot.runningTasks > 0 ? (
									<span aria-hidden title={tasks} className="flex shrink-0 items-center gap-1 text-caption text-muted-foreground tabular-nums">
										<LoaderCircle size={12} className="animate-spin text-status-working motion-reduce:animate-none" />
										{bot.runningTasks}
									</span>
								) : null}
								{unread ? <span aria-hidden className="size-2 shrink-0 rounded-full bg-logo-accent" /> : null}
							</span>
						</span>
					</Pressable>
				</li>
			</ContextMenuTrigger>
			<ContextMenuContent>
				<ContextMenuItem onSelect={onEdit}>
					<Pencil />
					Details
				</ContextMenuItem>
				<ContextMenuItem onSelect={() => void change(bot, { pinned: !bot.pinned })}>
					{bot.pinned ? <PinOff /> : <Pin />}
					{bot.pinned ? "Unpin" : "Pin"}
				</ContextMenuItem>
				{unread ? (
					// The daemon stops at the last item there is.
					<ContextMenuItem onSelect={() => void change(bot, { readSequence: Number.MAX_SAFE_INTEGER })}>
						<MailOpen />
						Mark as read
					</ContextMenuItem>
				) : null}
				<ContextMenuSeparator />
				<ContextMenuItem className={actionMenuDestructiveItemClass} onSelect={onDelete}>
					<Trash2 />
					Delete bot
				</ContextMenuItem>
			</ContextMenuContent>
		</ContextMenu>
	);
}
