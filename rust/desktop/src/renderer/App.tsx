import { useEffect, useRef, useState } from "react";
import { getBridge } from "./bridge";
import { useDaemonState, useProjects } from "./hooks";
import { api, describeError } from "./lib/api";
import { HomePage } from "./components/HomePage";
import type { Notice } from "./components/PageLayout";
import { ProjectPage } from "./components/ProjectPage";
import { Sidebar } from "./components/Sidebar";

/** A project page remembers which list version was current when it opened. */
type View = { kind: "home" } | { kind: "project"; id: string; since: number };

export function App() {
	const daemon = useDaemonState();
	const { projects, loading, version, refresh } = useProjects(daemon);
	const [view, setView] = useState<View>({ kind: "home" });
	const [adding, setAdding] = useState(false);
	const [notice, setNotice] = useState<Notice | null>(null);

	const selected = view.kind === "project" ? projects.find((p) => p.id === view.id) : undefined;

	// Leave a project's page once a list loaded after it opened no longer has
	// it (removed here or elsewhere). A list from before it opened, such as the
	// one racing a fresh add, does not count.
	useEffect(() => {
		if (view.kind === "project" && !loading && !selected && version > view.since) setView({ kind: "home" });
	}, [view, loading, selected, version]);

	// Read through a ref: openProject also runs after awaits, when the
	// render-time value would be stale.
	const versionRef = useRef(version);
	versionRef.current = version;
	const openProject = (id: string) => setView({ kind: "project", id, since: versionRef.current });

	const navigate = (next: { kind: "home" } | { kind: "project"; id: string }) => {
		setNotice(null);
		if (next.kind === "home") setView(next);
		else openProject(next.id);
	};

	const addProject = async () => {
		const path = await getBridge().pickFolder();
		if (!path) return;
		setAdding(true);
		setNotice(null);
		const res = await api.addProject(path);
		setAdding(false);
		if (res.ok) {
			await refresh();
			openProject(res.data.project.id);
			return;
		}
		const existing = res.error.details?.existingProjectId;
		if (res.error.code === "PATH_ALREADY_REGISTERED" && typeof existing === "string") {
			openProject(existing);
			setNotice({ tone: "info", message: "This folder is already a project." });
			return;
		}
		const { message, fix } = describeError(res.error);
		setNotice({ tone: "error", message, fix, subject: path });
	};

	return (
		<div className="flex h-full">
			<Sidebar
				daemon={daemon}
				projects={projects}
				loading={loading}
				selectedId={selected?.id ?? null}
				adding={adding}
				onHome={() => navigate({ kind: "home" })}
				onSelect={(id) => navigate({ kind: "project", id })}
				onAdd={addProject}
			/>
			<main className="flex min-w-0 flex-1 flex-col">
				{selected ? (
					<ProjectPage
						key={selected.id}
						summary={selected}
						notice={notice}
						onDismissNotice={() => setNotice(null)}
						onRemoved={() => {
							void refresh();
							navigate({ kind: "home" });
						}}
					/>
				) : (
					<HomePage
						daemon={daemon}
						projectCount={projects.length}
						loading={loading}
						adding={adding}
						notice={notice}
						onDismissNotice={() => setNotice(null)}
						onAdd={addProject}
					/>
				)}
			</main>
		</div>
	);
}
