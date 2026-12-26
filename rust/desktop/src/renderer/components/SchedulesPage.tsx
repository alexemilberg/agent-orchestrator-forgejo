import { useEffect, useState } from "react";
import { CalendarClock, CircleAlert, Ellipsis, LoaderCircle, MessageSquare, Pencil, Play, Plus, Trash2 } from "lucide-react";
import { DropdownMenu as DropdownMenuPrimitive } from "radix-ui";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Pressable } from "@/components/ui/pressable";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import type { ProjectSummary, SessionView } from "../../shared/bridge";
import { daemonOf } from "../../shared/daemon-ids";
import type { SchedulesState } from "../hooks";
import { api } from "../lib/api";
import { describeTrigger, isOver, isPlainSchedule, localTimezone, nextRunLabel, schedulesFor, type Schedule, type ScheduleRun } from "../lib/schedules";
import type { AppMode } from "../lib/app-mode";
import { Page } from "./PageLayout";
import { openScheduleDialog } from "./ScheduleDialog";
import { sessionTitle } from "./SessionStatus";
import { actionMenuDestructiveItemClass } from "./ui/context-menu";
import { OptionMenu, OptionMenuContent, OptionMenuItem, OptionMenuSeparator } from "./ui/option-menu";

/** Re-render once a minute, so "Today 09:00" turns into "Tomorrow 09:00" on time. */
export function useMinute(): Date {
	const [now, setNow] = useState(() => new Date());
	useEffect(() => {
		const timer = setInterval(() => setNow(new Date()), 60_000);
		return () => clearInterval(timer);
	}, []);
	return now;
}

/**
 * Every daemon's schedules, as one list: what runs, when, and where; each
 * with a switch, Run now, Edit and Delete. A row whose last run failed says
 * why on its alert icon; one that started a chat opens it.
 */
export function SchedulesPage({
	state,
	mode,
	canCreate,
	projects,
	sessions,
	daemonLabels,
	onOpenSession,
}: {
	state: SchedulesState;
	/** Chat mode lists and makes schedules of plain chats; code mode, schedules in projects. */
	mode: AppMode;
	/** A project to schedule in (code mode), or a computer to run plain chats on (chat mode). */
	canCreate: boolean;
	projects: ProjectSummary[];
	sessions: SessionView[];
	daemonLabels?: ReadonlyMap<string, string>;
	onOpenSession: (projectId: string, id: string) => void;
}) {
	const now = useMinute();
	const [deleting, setDeleting] = useState<Schedule | null>(null);
	const [error, setError] = useState<string | null>(null);
	const { lastRuns, loaded } = state;
	// The two modes never mix: each lists its own schedules.
	const schedules = schedulesFor(mode, state.schedules);
	const plainMode = mode === "chat";
	const openNew = () => openScheduleDialog({ plain: plainMode });
	const sessionOf = (id: string | undefined) => (id ? sessions.find((s) => s.id === id) : undefined);

	const act = async (what: string, run: () => Promise<{ ok: true } | { ok: false; error: { message: string } }>) => {
		setError(null);
		const res = await run();
		if (!res.ok) setError(`Could not ${what}: ${res.error.message}`);
	};

	const newSchedule = (
		<Button variant="quiet" size="sm" disabled={!canCreate} onClick={openNew}>
			<Plus />
			New schedule
		</Button>
	);

	return (
		<Page title="Schedules" actions={schedules.length > 0 ? newSchedule : undefined} notice={error ? { tone: "error", message: error } : null} onDismissNotice={() => setError(null)}>
			{!loaded ? (
				<div role="status" className="flex items-center gap-2 text-label text-muted-foreground">
					<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
					Loading schedules
				</div>
			) : schedules.length === 0 ? (
				<div className="flex flex-col items-start gap-3 pt-10">
					<h2 className="m-0 text-heading-sm font-medium">No schedules yet</h2>
					<p className="m-0 text-body text-muted-foreground">
						{plainMode
							? "Send a prompt on a timetable, like a morning news briefing. Each run starts a plain chat. They run on the computer, so the app can be closed."
							: projects.length === 0
								? "Add a project first: a schedule starts its chats in a project."
								: "Send a prompt on a timetable, like a morning triage or a weekly report. They run on the daemon, so the app can be closed."}
					</p>
					<Button variant="secondary" disabled={!canCreate} onClick={openNew}>
						<CalendarClock />
						New schedule
					</Button>
				</div>
			) : (
				<ul className="m-0 flex list-none flex-col overflow-hidden rounded-lg bg-card p-0">
					{schedules.map((s, i) => {
						const project = projects.find((p) => p.id === s.projectId);
						const where = daemonLabels?.get(daemonOf(s.id));
						const target = s.sessionId ? sessionOf(s.sessionId) : undefined;
						const trigger = describeTrigger(s, now);
						return (
							<ScheduleRow
								key={s.id}
								schedule={s}
								divider={i > 0}
								trigger={trigger}
								detail={[s.cron && s.timezone !== localTimezone() ? s.timezone : null, isPlainSchedule(s) ? (s.sessionId ? null : "New plain chat") : (project?.name ?? "Removed project"), where, s.sessionId ? `to ${target ? sessionTitle(target) : "a chat"}` : null].filter(Boolean).join(" · ")}
								next={nextRunLabel(s, lastRuns.get(s.id), now)}
								over={isOver(s, now)}
								lastRun={lastRuns.get(s.id)}
								onEdit={() => openScheduleDialog({ schedule: s, session: target })}
								onToggle={(on) => void act(on ? "turn the schedule on" : "turn the schedule off", () => api.updateSchedule(s.id, { enabled: on }))}
								onRunNow={() =>
									void act("run the schedule", async () => {
										const res = await api.runSchedule(s.id);
										if (res.ok && res.data.run.status === "failed") return { ok: false, error: { message: res.data.run.note ?? "the run failed" } };
										if (res.ok && res.data.run.sessionId && !s.sessionId) onOpenSession(s.projectId, res.data.run.sessionId);
										return res;
									})
								}
								onDelete={() => setDeleting(s)}
								onOpenRun={(run) => run.sessionId && onOpenSession(s.projectId, run.sessionId)}
							/>
						);
					})}
				</ul>
			)}
			<DeleteScheduleDialog schedule={deleting} onClose={() => setDeleting(null)} />
		</Page>
	);
}

function ScheduleRow({
	schedule: s,
	divider,
	trigger,
	detail,
	next,
	over,
	lastRun,
	onEdit,
	onToggle,
	onRunNow,
	onDelete,
	onOpenRun,
}: {
	schedule: Schedule;
	divider: boolean;
	trigger: { text: string; cron?: string };
	detail: string;
	next: string;
	/** A one-off whose time has passed: it needs a new time, not the switch. */
	over: boolean;
	lastRun?: ScheduleRun;
	onEdit: () => void;
	onToggle: (on: boolean) => void;
	onRunNow: () => void;
	onDelete: () => void;
	onOpenRun: (run: ScheduleRun) => void;
}) {
	const failed = lastRun?.status === "failed" || lastRun?.status === "skipped";
	return (
		<li className={cn("flex items-center gap-3 py-2 pr-2 pl-1", divider && "border-t border-border")}>
			<Pressable onClick={onEdit} className="flex min-w-0 flex-1 flex-col items-start gap-0.5 rounded-md px-2 py-1 text-left outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring">
				<span className={cn("max-w-full truncate text-control font-medium", !s.enabled && "text-muted-foreground")}>{s.name}</span>
				<span className="flex max-w-full min-w-0 items-center gap-1 text-label text-muted-foreground">
					<span className="shrink-0">{trigger.text}</span>
					{trigger.cron ? <code className="shrink-0 font-mono text-caption">{trigger.cron}</code> : null}
					<span className="min-w-0 truncate">· {detail}</span>
				</span>
			</Pressable>
			<div className="flex shrink-0 items-center gap-2">
				{lastRun && failed ? (
					<span title={`Last run ${lastRun.status}: ${lastRun.note ?? ""}`} aria-label={`Last run ${lastRun.status}: ${lastRun.note ?? ""}`} role="img">
						<CircleAlert aria-hidden size={14} className={lastRun.status === "failed" ? "text-destructive" : "text-(--color-status-in-review)"} />
					</span>
				) : null}
				<span className={cn("min-w-24 text-right text-label tabular-nums", s.enabled ? "text-foreground" : "text-muted-foreground")} title={s.nextRunAt ? `Next run ${new Date(s.nextRunAt).toLocaleString()}` : undefined}>
					{next}
				</span>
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
						{lastRun?.sessionId && lastRun.status === "started" ? (
							<OptionMenuItem onSelect={() => onOpenRun(lastRun)}>
								<MessageSquare aria-hidden className="size-icon-lg" />
								Open last chat
							</OptionMenuItem>
						) : null}
						<OptionMenuSeparator />
						<OptionMenuItem className={actionMenuDestructiveItemClass} onSelect={onDelete}>
							<Trash2 aria-hidden className="size-icon-lg" />
							Delete…
						</OptionMenuItem>
					</OptionMenuContent>
				</OptionMenu>
			</div>
		</li>
	);
}

/** Asks before a schedule (or a bot's routine) is deleted; open while `schedule` is set. */
export function DeleteScheduleDialog({ schedule, onClose }: { schedule: Schedule | null; onClose: () => void }) {
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const remove = async () => {
		if (!schedule) return;
		setBusy(true);
		setError(null);
		const res = await api.deleteSchedule(schedule.id);
		setBusy(false);
		if (res.ok) onClose();
		else setError(res.error.message);
	};
	return (
		<Dialog
			open={schedule !== null}
			onOpenChange={(open) => {
				if (!open && !busy) {
					setError(null);
					onClose();
				}
			}}
		>
			<DialogContent className="max-w-md" showCloseButton={false}>
				<DialogHeader>
					<DialogTitle className="text-subtitle">Delete “{schedule?.name}”?</DialogTitle>
					<DialogDescription className="text-body">{schedule?.kind === "bot" ? "It stops running. What it found so far stays in the chat." : "It stops running and its run history goes. Chats it started stay."}</DialogDescription>
				</DialogHeader>
				{error ? (
					<p role="alert" className="m-0 text-label text-destructive">
						{error}
					</p>
				) : null}
				<DialogFooter className="flex-row justify-end gap-2">
					<Button variant="secondary" disabled={busy} onClick={onClose}>
						Cancel
					</Button>
					<Button variant="destructive" disabled={busy} onClick={() => void remove()}>
						{busy ? "Deleting…" : "Delete"}
					</Button>
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}
