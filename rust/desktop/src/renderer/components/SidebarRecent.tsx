import { useMemo } from "react";
import { Archive, ArchiveArrowUp, CircleCheck, Undo2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { DaemonInfo, ProjectSummary, SessionView } from "../../shared/bridge";
import { daemonOf } from "../../shared/daemon-ids";
import { sessionTitle, statusText } from "./SessionStatus";
import { sessionRowTint, type RowTint } from "../lib/session-tint";
import { ChatContextMenu } from "./ChatContextMenu";
import { HostIcon } from "./HostIcon";
import { archiveChat, setChatFinished, unarchiveChat } from "./EndChat";
import { endsAtLabel } from "../lib/ended-chats";
import { isPlainChat } from "../lib/app-mode";
import { projectHues, recentChats, stripeStatus, type StripeStatus } from "../lib/recent-chats";

// The card's status as its left and right borders. Written out in full so Tailwind finds them.
// On a card with no fill the borders are the theme's status hue.
const EDGE: Record<StripeStatus, string> = {
	working: "border-x-tint-working",
	asking: "border-x-tint-asking",
	ready: "border-x-tint-ready",
	failed: "border-x-tint-failed",
	settled: "border-x-passive",
};
// On a filled card the same hue would vanish, so the borders take the fill's text colour.
const EDGE_ON_FILL: Record<StripeStatus, string> = {
	working: "border-x-tint-working-foreground",
	asking: "border-x-tint-asking-foreground",
	ready: "border-x-tint-ready-foreground",
	failed: "border-x-tint-failed-foreground",
	settled: "border-x-passive",
};

/**
 * A sidebar chat row's actions, under the pointer or keyboard focus: Archive
 * (or Unarchive) and Done. Done acts at once; the daemon ends the chat 12
 * hours later. A chat marked done shows here only while it is on screen, with
 * Undo in Done's place.
 */
export function ChatRowActions({ session, title, tint }: { session: SessionView; title: string; tint: RowTint | undefined }) {
	// A plain chat has no worktree to keep or remove.
	const plain = isPlainChat(session);
	return (
		<div className="absolute inset-y-0 right-1 flex items-center opacity-0 group-hover/chat:opacity-100 group-has-[:focus-visible]/chat:opacity-100">
			{!session.endsAt ? (
				// An archived chat shows here only while it is on screen; this brings it back.
				<Button
					variant="quiet"
					size="icon-xs"
					aria-label={session.doneAt ? `Unarchive ${title}` : `Archive ${title}`}
					title={session.doneAt ? "Unarchive" : plain ? "Archive" : "Archive (keeps the worktree)"}
					onClick={() => (session.doneAt ? void unarchiveChat(session) : archiveChat(session))}
					// On a coloured row it takes the row's text colour, as Done does.
					className={tint?.text}
				>
					{session.doneAt ? <ArchiveArrowUp /> : <Archive />}
				</Button>
			) : null}
			<Button
				variant="quiet"
				size="icon-xs"
				aria-label={session.endsAt ? `Undo done: ${title}` : `Mark ${title} as done`}
				title={
					session.endsAt
						? `Undo done (it would end ${endsAtLabel(session.endsAt)})`
						: plain
							? "Done (ends the chat in 12 hours)"
							: "Done (ends the chat and removes the worktree in 12 hours)"
				}
				onClick={() => void setChatFinished(session, !session.endsAt)}
				// On a coloured row it rests in the row's text colour; muted grey would not read on the fill.
				className={tint?.action}
			>
				{session.endsAt ? <Undo2 /> : <CircleCheck />}
			</Button>
		</div>
	);
}

/**
 * The flat sidebar: every project's open chats in one list, the newest first.
 * Each row is two lines, the project over the chat's title, so the project a
 * chat belongs to reads without a tree to open.
 */
export function RecentChats({
	daemons,
	projects,
	sessions,
	unseenChats,
	selectedSessionId,
	onSelectSession,
}: {
	daemons: DaemonInfo[] | null;
	projects: ProjectSummary[];
	sessions: SessionView[];
	unseenChats: ReadonlySet<string>;
	selectedSessionId: string | null;
	onSelectSession: (projectId: string, id: string) => void;
}) {
	const chats = useMemo(() => recentChats(sessions, selectedSessionId), [sessions, selectedSessionId]);
	const projectNames = useMemo(() => new Map(projects.map((p) => [p.id, p.name])), [projects]);
	const hues = useMemo(() => projectHues(projects.map((p) => p.id)), [projects]);
	// With several daemons, the row has an icon for the daemon too: two can have a project of the same name.
	const daemonLabels = daemons && daemons.length > 1 ? new Map(daemons.map((d) => [d.id, d.label])) : null;

	if (chats.length === 0) {
		return <p className="m-0 px-1.5 py-1 text-caption text-passive">{sessions.length > 0 ? "No open chats" : "No chats yet"}</p>;
	}
	return (
		<ul aria-label="Recent chats" className="m-0 flex list-none flex-col gap-[5px] p-0">
			{chats.map((s) => {
				const current = s.id === selectedSessionId;
				const title = sessionTitle(s);
				const project = projectNames.get(s.projectId) ?? "Unknown project";
				const daemon = daemonLabels?.get(daemonOf(s.projectId));
				const unseen = unseenChats.has(s.id);
				const stripe = stripeStatus(s, unseen);
				// Here only a finished turn not yet seen fills the card (green); every other status is the side edges alone.
				const tint = current || stripe !== "ready" ? undefined : sessionRowTint(s, unseen);
				return (
					<ChatContextMenu key={s.id} session={s}>
						<li className="group/chat relative">
							<button
								type="button"
								aria-current={current ? "page" : undefined}
								aria-label={`${title}, in ${project}${daemon ? ` on ${daemon}` : ""}`}
								title={`${project}${daemon ? ` (${daemon})` : ""}\n${title} (${statusText(s)})`}
								onClick={() => onSelectSession(s.projectId, s.id)}
								className={cn(
									"flex w-full flex-col gap-0.5 rounded-md py-1.5 pr-1.5 text-left text-muted-foreground outline-none",
									// The card's status as its side edges; the left padding gives back the border's width so text lines up.
									stripe ? cn("border-x-[3px] pl-[9px]", (tint ? EDGE_ON_FILL : EDGE)[stripe]) : "pl-3",
										// A working chat's edges breathe (styles.css), so a running chat reads as alive.
										stripe === "working" && "working-edge",
									"hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring group-hover/chat:text-foreground",
									!s.isTerminated && "group-hover/chat:pr-14 group-has-[:focus-visible]/chat:pr-14",
									// A row with a status is a card a shade lighter than the sidebar; a status fill replaces it.
									// A quiet chat (read, not working) has no background until it is under the pointer.
									current
										? "bg-foreground/[0.13] text-foreground hover:bg-foreground/[0.13] group-hover/chat:bg-foreground/[0.13]"
										: (tint?.row ?? cn("hover:bg-foreground/[0.08] group-hover/chat:bg-foreground/[0.08]", stripe && "bg-foreground/[0.05]")),
								)}
							>
								{/* The project heads the row; on a coloured row it takes the row's colour, softened. */}
								<span className={cn("flex w-full min-w-0 items-center gap-1.5 text-label font-normal", tint ? "opacity-80" : "text-passive")}>
									{/* The project's own colour, so a project is known by its marker before its name is read. */}
									<span
										aria-hidden
										className={cn("size-2 shrink-0 rounded-[2px]", tint && "ring-1 ring-current/40")}
										style={{ backgroundColor: `var(--color-term-${hues.get(s.projectId) ?? "white"})` }}
									/>
									<span className="truncate">{project}</span>
									{daemon ? <HostIcon id={s.projectId} name={daemon} /> : null}
								</span>
								{/* No status glyph here: the side edges, the row's fill and its tooltip carry the status. */}
								<span className="w-full min-w-0 truncate text-label font-semibold">{title}</span>
							</button>
							{!s.isTerminated ? <ChatRowActions session={s} title={title} tint={tint} /> : null}
						</li>
					</ChatContextMenu>
				);
			})}
		</ul>
	);
}
