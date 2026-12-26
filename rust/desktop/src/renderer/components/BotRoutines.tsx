import { useState } from "react";
import { CircleAlert, Ellipsis, Pencil, Play, Trash2 } from "lucide-react";
import { DropdownMenu as DropdownMenuPrimitive } from "radix-ui";
import { Button } from "@/components/ui/button";
import { Pressable } from "@/components/ui/pressable";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import type { SchedulesState } from "../hooks";
import { api } from "../lib/api";
import type { Bot } from "../lib/bots";
import { describeTrigger, isOver, nextRunLabel, type Schedule, type ScheduleRun } from "../lib/schedules";
import { Empty } from "./RailSection";
import { openScheduleDialog } from "./ScheduleDialog";
import { DeleteScheduleDialog, useMinute } from "./SchedulesPage";
import { actionMenuDestructiveItemClass } from "./ui/context-menu";
import { OptionMenu, OptionMenuContent, OptionMenuItem, OptionMenuSeparator } from "./ui/option-menu";

/** What a bot does on a timetable; each run is one of its tasks. */
export function BotRoutines({ bot, routines, lastRuns }: { bot: Bot; routines: Schedule[]; lastRuns: SchedulesState["lastRuns"] }) {
	const now = useMinute();
	const [deleting, setDeleting] = useState<Schedule | null>(null);
	const [error, setError] = useState<string | null>(null);

	const act = async (what: string, run: () => Promise<{ ok: true } | { ok: false; error: { message: string } }>) => {
		setError(null);
		const res = await run();
		if (!res.ok) setError(`Could not ${what}: ${res.error.message}`);
	};

	return (
		<>
			{error ? (
				<p role="alert" className="m-0 px-1.5 pb-1 text-label text-destructive">
					{error}
				</p>
			) : null}
			{routines.length === 0 ? (
				<Empty>Things {bot.name} does on a schedule, like a morning briefing.</Empty>
			) : (
				<ul className="m-0 flex list-none flex-col p-0">
					{routines.map((s) => (
						<RoutineRow
							key={s.id}
							routine={s}
							now={now}
							lastRun={lastRuns.get(s.id)}
							onEdit={() => openScheduleDialog({ schedule: s, bot })}
							onToggle={(on) => void act(on ? "turn it on" : "turn it off", () => api.updateSchedule(s.id, { enabled: on }))}
							onRunNow={() =>
								void act("run it", async () => {
									const res = await api.runSchedule(s.id);
									return res.ok && res.data.run.status === "failed" ? { ok: false, error: { message: res.data.run.note ?? "the run failed" } } : res;
								})
							}
							onDelete={() => setDeleting(s)}
						/>
					))}
				</ul>
			)}
			<DeleteScheduleDialog schedule={deleting} onClose={() => setDeleting(null)} />
		</>
	);
}

function RoutineRow({
	routine: s,
	now,
	lastRun,
	onEdit,
	onToggle,
	onRunNow,
	onDelete,
}: {
	routine: Schedule;
	now: Date;
	lastRun?: ScheduleRun;
	onEdit: () => void;
	onToggle: (on: boolean) => void;
	onRunNow: () => void;
	onDelete: () => void;
}) {
	const trigger = describeTrigger(s, now);
	const over = isOver(s, now);
	const missed = lastRun?.status === "failed" || lastRun?.status === "skipped" ? `Last run ${lastRun.status}: ${lastRun.note ?? ""}` : null;
	return (
		<li className="flex items-center gap-1 rounded-md pr-1 hover:bg-interactive-hover">
			<Pressable onClick={onEdit} title={s.cron && s.enabled ? `Next: ${nextRunLabel(s, lastRun, now)}` : undefined} className="flex min-w-0 flex-1 flex-col rounded-md px-1.5 py-1.5">
				<span className={cn("truncate text-label", !s.enabled && "text-muted-foreground")}>{s.name}</span>
				<span className="truncate text-caption text-muted-foreground">
					{trigger.cron ? <code className="font-mono">{trigger.cron}</code> : trigger.text}
					{over ? ` · ${nextRunLabel(s, lastRun, now)}` : ""}
				</span>
			</Pressable>
			{missed ? (
				<span title={missed} aria-label={missed} role="img" className="flex shrink-0">
					<CircleAlert aria-hidden size={14} className={lastRun?.status === "failed" ? "text-destructive" : "text-(--color-status-in-review)"} />
				</span>
			) : null}
			<Switch aria-label={`${s.enabled ? "Turn off" : "Turn on"} ${s.name}`} checked={s.enabled} disabled={over} title={over ? "Edit it to pick a new time" : undefined} onCheckedChange={onToggle} />
			<OptionMenu>
				<DropdownMenuPrimitive.Trigger asChild>
					<Button variant="quiet" size="icon-xs" aria-label={`${s.name} actions`} title="Actions">
						<Ellipsis />
					</Button>
				</DropdownMenuPrimitive.Trigger>
				<OptionMenuContent align="end">
					<OptionMenuItem onSelect={onRunNow}>
						<Play aria-hidden className="size-icon-lg" />
						Run now
					</OptionMenuItem>
					<OptionMenuItem onSelect={onEdit}>
						<Pencil aria-hidden className="size-icon-lg" />
						Edit…
					</OptionMenuItem>
					<OptionMenuSeparator />
					<OptionMenuItem className={actionMenuDestructiveItemClass} onSelect={onDelete}>
						<Trash2 aria-hidden className="size-icon-lg" />
						Delete…
					</OptionMenuItem>
				</OptionMenuContent>
			</OptionMenu>
		</li>
	);
}
