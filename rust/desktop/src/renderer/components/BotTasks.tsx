import { useState } from "react";
import { CircleAlert, CircleCheck, CircleHelp, CircleSlash, LoaderCircle, Square } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { api } from "../lib/api";
import { taskTime, type BotTask } from "../lib/bots";

const TASK_STATES = {
	running: { Icon: LoaderCircle, className: "animate-spin text-status-working motion-reduce:animate-none", label: "Working" },
	completed: { Icon: CircleCheck, className: "text-muted-foreground", label: "Done" },
	failed: { Icon: CircleAlert, className: "text-destructive", label: "Failed" },
	stopped: { Icon: CircleSlash, className: "text-muted-foreground", label: "Stopped" },
} as const;

export function TaskIcon({ task }: { task: BotTask }) {
	const { Icon, className } = task.approvals?.length ? { Icon: CircleHelp, className: "text-status-in-review" } : TASK_STATES[task.state];
	return <Icon aria-hidden size={16} className={cn("shrink-0", className)} />;
}

/** What a task is up to, on one line: its step while it works, else how it ended. */
export function taskLine(task: BotTask): string {
	if (task.approvals?.length) return "Needs your OK";
	if (task.state === "running") return task.step ?? "Getting started";
	return `${TASK_STATES[task.state].label} ${task.state === "completed" ? "in" : "after"} ${taskTime(task)}`;
}

/** Stops a task for good. */
export function StopTask({ task }: { task: BotTask }) {
	const [stopping, setStopping] = useState(false);
	const [failed, setFailed] = useState<string | null>(null);
	return (
		<Button
			variant="quiet"
			size="icon-sm"
			aria-label={`Stop ${task.title}`}
			title={failed ?? "Stop this task"}
			disabled={stopping}
			onClick={() => {
				setStopping(true);
				void api.stopBotTask(task.botId, task.id).then((res) => {
					setStopping(false);
					setFailed(res.ok ? null : res.error.message);
				});
			}}
		>
			<Square className={cn("size-3", failed && "text-destructive")} />
		</Button>
	);
}
