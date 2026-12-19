import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { ChevronRight, TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import type { Project, ProjectSummary, SessionView } from "../../shared/bridge";
import { api } from "../lib/api";
import { splitChats } from "../lib/ended-chats";
import { useDaemonEvents } from "../hooks";
import { DetailList, DetailRow, Page, type Notice } from "./PageLayout";
import { ChatContextMenu } from "./ChatContextMenu";
import { NewChatComposer } from "./NewChatComposer";
import { SessionGlyph, sessionTitle, statusText } from "./SessionStatus";

const AGENT_NAMES: Record<string, string> = { "claude-code": "Claude Code" };

export function ProjectPage({
	summary,
	sessions,
	notice,
	onDismissNotice,
	onRemoved,
	onOpenSession,
}: {
	summary: ProjectSummary;
	sessions: SessionView[];
	notice: Notice | null;
	onDismissNotice: () => void;
	onRemoved: () => void;
	onOpenSession: (id: string) => void;
}) {
	const [project, setProject] = useState<Project | null>(null);
	const [loadError, setLoadError] = useState<string | null>(null);
	const id = summary.id;

	const load = useCallback(async () => {
		const res = await api.getProject(id);
		if (res.ok) {
			setProject(res.data.project);
			setLoadError(null);
		} else if (res.status !== 404) {
			setLoadError(res.error.message);
		}
	}, [id]);

	useEffect(() => {
		setProject(null);
		setLoadError(null);
		void load();
	}, [load]);

	useDaemonEvents((event) => {
		if (event.projectId === id && event.type !== "project_removed") void load();
	});

	const folderMissing = project?.folderMissing ?? summary.folderMissing;

	return (
		<Page
			title={summary.name}
			notice={notice}
			onDismissNotice={onDismissNotice}
			actions={<RemoveProjectButton summary={summary} onRemoved={onRemoved} />}
		>
			<section className="flex flex-col gap-4">
				<h1 className="m-0 text-heading-sm font-semibold">{summary.name}</h1>
				{folderMissing ? (
					<p role="status" className="m-0 flex items-center gap-2 text-label text-status-in-review">
						<TriangleAlert aria-hidden size={14} className="shrink-0" />
						The folder is missing. Move it back, or remove the project.
					</p>
				) : null}
				<DetailList>
					<DetailRow label="Folder" value={summary.path} mono />
					<DetailRow label="Repository" value={project ? project.repo || "No remote" : "…"} mono={Boolean(project?.repo)} muted={project !== null && !project.repo} />
					<DetailRow
						label="Default branch"
						value={project ? (project.defaultBranch === "auto" ? "Detected when a session starts" : project.defaultBranch) : "…"}
						mono={project !== null && project.defaultBranch !== "auto"}
						muted={project?.defaultBranch === "auto"}
					/>
					<DetailRow label="Session prefix" value={summary.sessionPrefix} mono />
					<DetailRow label="Agent" value={project ? (AGENT_NAMES[project.agent] ?? project.agent) : "…"} />
				</DetailList>
				{loadError ? (
					<p role="alert" className="m-0 text-label text-destructive">
						{loadError}
					</p>
				) : null}
			</section>
			<ChatsSection projectId={id} sessions={sessions} disabled={folderMissing} onOpen={onOpenSession} />
		</Page>
	);
}

function RemoveProjectButton({ summary, onRemoved }: { summary: ProjectSummary; onRemoved: () => void }) {
	const [open, setOpen] = useState(false);
	const [removing, setRemoving] = useState(false);
	const [error, setError] = useState<string | null>(null);

	const remove = async () => {
		setRemoving(true);
		setError(null);
		const res = await api.removeProject(summary.id);
		setRemoving(false);
		if (res.ok || res.status === 404) {
			setOpen(false);
			onRemoved();
		} else {
			setError(res.error.message);
		}
	};

	return (
		<Dialog
			open={open}
			onOpenChange={(next) => {
				setOpen(next);
				if (!next) setError(null);
			}}
		>
			<Button variant="destructive-ghost" size="sm" onClick={() => setOpen(true)}>
				Remove project
			</Button>
			<DialogContent className="max-w-md" showCloseButton={false}>
				<DialogHeader>
					<DialogTitle className="text-subtitle">Remove {summary.name}?</DialogTitle>
					<DialogDescription className="text-body">
						orc stops tracking this project. The folder and its files stay where they are, and you can add it again later.
					</DialogDescription>
				</DialogHeader>
				{error ? (
					<p role="alert" className="m-0 text-label text-destructive">
						{error}
					</p>
				) : null}
				<DialogFooter className="flex-row justify-end">
					<DialogClose asChild>
						<Button variant="secondary" size="sm" disabled={removing}>
							Cancel
						</Button>
					</DialogClose>
					<Button variant="destructive" size="sm" onClick={remove} disabled={removing}>
						{removing ? "Removing…" : "Remove project"}
					</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}

function ChatsSection({ projectId, sessions, disabled, onOpen }: { projectId: string; sessions: SessionView[]; disabled: boolean; onOpen: (id: string) => void }) {
	const { open, archived, done } = useMemo(() => splitChats(sessions), [sessions]);

	return (
		<section aria-labelledby="chats-heading" className="flex flex-col gap-3">
			<h2 id="chats-heading" className="m-0 text-subtitle font-semibold">
				Chats
			</h2>
			{/* The agent's catalog is read again after each chat starts. */}
			<NewChatComposer projectId={projectId} disabled={disabled} catalogKey={String(sessions.length)} onStarted={onOpen} />
			{open.length > 0 ? (
				<ChatList sessions={open} onOpen={onOpen} />
			) : (
				<p className="m-0 text-label text-muted-foreground">{archived.length + done.length > 0 ? "No open chats." : "No chats yet."}</p>
			)}
			{archived.length > 0 ? <FoldedChats label="Archived" sessions={archived} onOpen={onOpen} /> : null}
			{done.length > 0 ? <FoldedChats label="Done" sessions={done} onOpen={onOpen} /> : null}
		</section>
	);
}

function ChatList({ sessions, onOpen, id }: { sessions: SessionView[]; onOpen: (id: string) => void; id?: string }) {
	return (
		<ul id={id} className="m-0 flex list-none flex-col p-0">
			{sessions.map((s) => (
				<ChatContextMenu key={s.id} session={s}>
					<li>
						<button
							type="button"
							onClick={() => onOpen(s.id)}
							className="flex h-8 w-full items-center gap-2.5 rounded-md px-2 text-left text-control outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring"
						>
							<SessionGlyph session={s} />
							<span className="min-w-0 flex-1 truncate">{sessionTitle(s)}</span>
							<span className="shrink-0 text-caption text-muted-foreground">{statusText(s)}</span>
						</button>
					</li>
				</ChatContextMenu>
			))}
		</ul>
	);
}

/** Archived or done (ended) chats, which the sidebar hides; folded away until asked for. */
function FoldedChats({ label, sessions, onOpen }: { label: string; sessions: SessionView[]; onOpen: (id: string) => void }) {
	const [shown, setShown] = useState(false);
	const listId = useId();
	return (
		<div className="flex flex-col gap-1">
			<button
				type="button"
				aria-expanded={shown}
				aria-controls={listId}
				onClick={() => setShown((s) => !s)}
				className="flex h-7 w-fit items-center gap-1.5 rounded-md px-2 text-label text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
			>
				<ChevronRight
					aria-hidden
					size={14}
					className={cn("transition-[rotate] duration-150 ease-out motion-reduce:transition-none", shown && "rotate-90")}
				/>
				{label} ({sessions.length})
			</button>
			{shown ? <ChatList id={listId} sessions={sessions} onOpen={onOpen} /> : null}
		</div>
	);
}
