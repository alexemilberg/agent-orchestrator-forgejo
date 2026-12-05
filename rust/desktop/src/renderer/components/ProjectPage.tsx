import { useCallback, useEffect, useState } from "react";
import { TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import type { Project, ProjectSummary } from "../../shared/bridge";
import { api } from "../lib/api";
import { useDaemonEvents } from "../hooks";
import { DetailList, DetailRow, Page, type Notice } from "./PageLayout";

const AGENT_NAMES: Record<string, string> = { "claude-code": "Claude Code" };

export function ProjectPage({
	summary,
	notice,
	onDismissNotice,
	onRemoved,
}: {
	summary: ProjectSummary;
	notice: Notice | null;
	onDismissNotice: () => void;
	onRemoved: () => void;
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
						Orchestrator stops tracking this project. The folder and its files stay where they are, and you can add it again later.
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
