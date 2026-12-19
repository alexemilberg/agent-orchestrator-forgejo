import { Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Daemons } from "../hooks";
import { DaemonPanels } from "./DaemonPanel";
import { Page, type Notice } from "./PageLayout";

export function HomePage({
	daemons,
	projectCount,
	loading,
	adding,
	notice,
	onDismissNotice,
	onAdd,
}: {
	daemons: Daemons;
	projectCount: number;
	loading: boolean;
	adding: boolean;
	notice: Notice | null;
	onDismissNotice: () => void;
	onAdd: () => void;
}) {
	// No project on any daemon yet: offer to add one (to any daemon that is up).
	const firstRun = (daemons ?? []).some((d) => d.state.phase === "ready") && !loading && projectCount === 0;
	return (
		<Page title="Home" notice={notice} onDismissNotice={onDismissNotice}>
			{firstRun ? (
				<section className="flex flex-col items-start gap-3">
					<h1 className="m-0 text-heading-sm font-semibold">Add your first project</h1>
					<p className="m-0 text-body text-muted-foreground">Clone a repository, or choose a folder with a Git repository that has at least one commit.</p>
					<Button onClick={onAdd} disabled={adding}>
						<Plus />
						{adding ? "Adding…" : "Add project"}
					</Button>
				</section>
			) : (
				<DaemonPanels daemons={daemons} />
			)}
		</Page>
	);
}
