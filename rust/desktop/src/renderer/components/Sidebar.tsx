import { Folder, FolderX, LoaderCircle, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { DaemonState, ProjectSummary } from "../../shared/bridge";
import { StatusGlyph, statusLabel } from "./DaemonPanel";

export function Sidebar({
	daemon,
	projects,
	loading,
	selectedId,
	adding,
	onHome,
	onSelect,
	onAdd,
}: {
	daemon: DaemonState;
	projects: ProjectSummary[];
	loading: boolean;
	selectedId: string | null;
	adding: boolean;
	onHome: () => void;
	onSelect: (id: string) => void;
	onAdd: () => void;
}) {
	const ready = daemon.phase === "ready";
	return (
		<aside className="flex w-[240px] shrink-0 flex-col border-r border-border bg-sidebar text-sidebar-foreground">
			<button
				type="button"
				data-sidebar-brand
				onClick={onHome}
				className="flex h-9 shrink-0 items-center gap-1.5 px-3 text-left text-control outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
			>
				<span className="font-semibold">Orchestrator</span>
				<span className="text-passive">Rust preview</span>
			</button>

			<div className="flex h-8 shrink-0 items-center justify-between pr-1.5 pl-3">
				<span className="text-caption text-muted-foreground">Projects</span>
				<Button variant="quiet" size="icon-xs" aria-label="Add project" title="Add project" onClick={onAdd} disabled={!ready || adding}>
					{adding ? <LoaderCircle className="animate-spin motion-reduce:animate-none" /> : <Plus />}
				</Button>
			</div>

			<nav aria-label="Projects" className="min-h-0 flex-1 overflow-y-auto px-1.5 pb-2">
				{ready && !loading && projects.length === 0 ? (
					<p className="m-0 px-1.5 py-1 text-caption text-passive">No projects yet</p>
				) : (
					<ul className="m-0 flex list-none flex-col p-0">
						{projects.map((project) => {
							const selected = project.id === selectedId;
							const Icon = project.folderMissing ? FolderX : Folder;
							return (
								<li key={project.id}>
									<button
										type="button"
										aria-current={selected ? "page" : undefined}
										title={project.folderMissing ? `${project.path} (folder missing)` : project.path}
										onClick={() => onSelect(project.id)}
										className={cn(
											"flex h-8 w-full items-center gap-2 rounded-md px-1.5 text-left text-control text-muted-foreground outline-none",
											"hover:bg-interactive-hover hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
											selected && "bg-interactive-active text-foreground hover:bg-interactive-active",
										)}
									>
										<Icon aria-hidden size={14} className={cn("shrink-0", project.folderMissing && "text-passive")} />
										<span className="truncate">{project.name}</span>
										{project.folderMissing ? <span className="sr-only">(folder missing)</span> : null}
									</button>
								</li>
							);
						})}
					</ul>
				)}
			</nav>

			<div className="flex h-9 shrink-0 items-center gap-2 border-t border-border px-3 text-caption text-muted-foreground">
				<StatusGlyph state={daemon} />
				<span>{statusLabel(daemon)}</span>
			</div>
		</aside>
	);
}
