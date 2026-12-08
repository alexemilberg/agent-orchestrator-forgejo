import { useState, type ReactNode } from "react";
import { CircleAlert, LoaderCircle, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { getBridge } from "../bridge";
import { useUpdateState } from "../hooks";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "./ui/tooltip";

/**
 * The updater in the sidebar footer, after the daemon status. Quiet unless
 * there is something to do: "Restart to update" once an update is downloaded,
 * progress while it downloads, a mark when the last check failed; otherwise a
 * check button that shows under the pointer or keyboard focus (the footer is
 * `group/footer`). Nothing in a development run.
 */
export function UpdateControl() {
	const state = useUpdateState();
	const [installing, setInstalling] = useState(false);
	// "Up to date" after a check the user asked for, until the pointer leaves.
	const [confirmed, setConfirmed] = useState(false);
	const check = () => {
		setConfirmed(false);
		void getBridge()
			.checkForUpdates()
			.then(() => setConfirmed(true));
	};

	switch (state.phase) {
		case "unsupported":
			return null;
		case "ready":
			return (
				<Hint label={`orc ${state.version} is ready`}>
					<Button
						variant="accent"
						size="xs"
						disabled={installing}
						onClick={() => {
							setInstalling(true);
							void getBridge()
								.installUpdate()
								.then((started) => {
									if (!started) setInstalling(false);
								});
						}}
					>
						{installing ? <LoaderCircle className="size-3 animate-spin motion-reduce:animate-none" /> : null}
						Restart to update
					</Button>
				</Hint>
			);
		case "downloading":
			return (
				<span role="status" title={`Downloading orc ${state.version}`} className="shrink-0 tabular-nums">
					Updating {state.percent}%
				</span>
			);
		case "checking":
			return (
				<Button variant="quiet" size="icon-xs" disabled aria-label="Checking for updates">
					<LoaderCircle className="size-3.5 animate-spin motion-reduce:animate-none" />
				</Button>
			);
		case "error":
			return (
				<Hint label={`Update failed: ${state.message}. Check again`}>
					<Button variant="quiet" size="icon-xs" aria-label={`Update failed: ${state.message}. Check again`} onClick={check}>
						<CircleAlert className="size-3.5" />
					</Button>
				</Hint>
			);
		case "idle":
			return (
				<span className="flex shrink-0 items-center gap-1" onPointerLeave={() => setConfirmed(false)}>
					{confirmed ? <span role="status">Up to date</span> : null}
					<Hint label={`orc ${state.current}. Check for updates`}>
						<Button
							variant="quiet"
							size="icon-xs"
							aria-label="Check for updates"
							onClick={check}
							className={cn(!confirmed && "opacity-0 group-hover/footer:opacity-100 focus-visible:opacity-100")}
						>
							<RefreshCw className="size-3.5" />
						</Button>
					</Hint>
				</span>
			);
	}
}

function Hint({ label, children }: { label: string; children: ReactNode }) {
	return (
		<TooltipProvider>
			<Tooltip>
				<TooltipTrigger asChild>{children}</TooltipTrigger>
				<TooltipContent side="top" sideOffset={4}>
					{label}
				</TooltipContent>
			</Tooltip>
		</TooltipProvider>
	);
}
