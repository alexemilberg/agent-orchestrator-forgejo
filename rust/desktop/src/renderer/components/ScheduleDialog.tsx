import { useEffect, useId, useState, useSyncExternalStore, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Select } from "@/components/ui/select";
import { cn } from "@/lib/utils";
import type { ProjectSummary, SessionView } from "../../shared/bridge";
import { daemonOf } from "../../shared/daemon-ids";
import { api } from "../lib/api";
import { APPROVAL_MODE_LABELS, APPROVAL_MODES } from "../lib/chat-defaults";
import { HARNESSES } from "../lib/composer-settings";
import {
	defaultTiming,
	localTimezone,
	REPEAT_LABELS,
	scheduleChanges,
	timingOf,
	triggerOf,
	WEEKDAYS,
	type Repeat,
	type Schedule,
	type ScheduleFields,
	type Timing,
	DEFAULT_HARNESS,
	isPlainSchedule,
	isRoutine,
	withRepeat,
} from "../lib/schedules";
import type { Daemons } from "../hooks";
import { storedDaemon } from "./PlainChatHome";
import { sessionTitle } from "./SessionStatus";

// Open from anywhere: the Schedules page, Cmd+K, a chat's menu.
interface Request {
	open: boolean;
	/** Edit this schedule; otherwise make a new one. */
	schedule?: Schedule;
	/** A new schedule in this project (qualified id). */
	projectId?: string;
	/** A new schedule that sends to this chat, in its project (a plain chat: on its computer). */
	session?: Pick<SessionView, "id" | "projectId" | "displayName">;
	/** A new routine of this bot's. */
	bot?: { id: string; name: string };
	/** A new schedule of plain chats (chat mode): no project, on a computer. */
	plain?: boolean;
	seq: number;
}
let request: Request = { open: false, seq: 0 };
const listeners = new Set<() => void>();
function setRequest(next: Request) {
	request = next;
	listeners.forEach((l) => l());
}

export function openScheduleDialog(options: Pick<Request, "schedule" | "projectId" | "session" | "bot" | "plain"> = {}): void {
	setRequest({ open: true, ...options, seq: request.seq + 1 });
}

/** Unattended runs stop at approval prompts, so a new schedule starts in Auto. */
const DEFAULT_APPROVAL = "auto";

const TEXTAREA =
	"min-h-24 w-full min-w-0 resize-y rounded-(--radius-control) border border-transparent bg-input/50 px-3 py-2 text-sm text-foreground outline-none placeholder:text-muted-foreground focus-visible:bg-interactive-hover disabled:cursor-not-allowed disabled:opacity-50";

function Field({ label, htmlFor, children, className }: { label: string; htmlFor?: string; children: ReactNode; className?: string }) {
	return (
		<div className={cn("flex min-w-0 flex-col gap-1.5", className)}>
			{htmlFor ? (
				<label htmlFor={htmlFor} className="text-label text-muted-foreground">
					{label}
				</label>
			) : (
				<span className="text-label text-muted-foreground">{label}</span>
			)}
			{children}
		</div>
	);
}

/**
 * The schedule dialog: a prompt, when to send it, and (for a schedule that
 * starts new chats) the project, agent and approval mode those chats start
 * with. Times are this computer's local time; the schedule keeps its
 * timezone, so it runs at the same wall-clock time on a server elsewhere.
 * Mount once, in the main window.
 */
export function ScheduleDialogHost({ projects, daemons, daemonLabels }: { projects: ProjectSummary[]; daemons: Daemons; daemonLabels?: ReadonlyMap<string, string> }) {
	const req = useSyncExternalStore(
		(l) => {
			listeners.add(l);
			return () => listeners.delete(l);
		},
		() => request,
	);
	const editing = req.schedule;
	// A bot's routine is made like a schedule of plain chats: no project, agent or approvals.
	const routine = editing ? isRoutine(editing) : req.bot !== undefined;
	const [projectId, setProjectId] = useState<string | null>(null);
	// A schedule of plain chats: no project; it runs on (and keeps its chats on) `plainDaemon`.
	const [plain, setPlain] = useState(false);
	const [plainDaemon, setPlainDaemon] = useState<string | null>(null);
	const readyDaemons = (daemons ?? []).filter((d) => d.state.phase === "ready");
	const [name, setName] = useState("");
	const [prompt, setPrompt] = useState("");
	const [timing, setTiming] = useState<Timing>(() => defaultTiming());
	const [harness, setHarness] = useState(DEFAULT_HARNESS);
	const [approval, setApproval] = useState<string>(DEFAULT_APPROVAL);
	const [saving, setSaving] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const ids = { name: useId(), prompt: useId(), time: useId(), date: useId(), minute: useId(), cron: useId() };

	useEffect(() => {
		if (!req.open) return;
		const s = req.schedule;
		setError(null);
		setSaving(false);
		if (s) {
			setPlain(isPlainSchedule(s) || isRoutine(s));
			setPlainDaemon(daemonOf(s.id));
			setProjectId(s.projectId);
			setName(s.name);
			setPrompt(s.prompt);
			setTiming(timingOf(s));
			setHarness(s.harness || DEFAULT_HARNESS);
			setApproval(s.permissionMode ?? "");
			return;
		}
		// A follow-up on a plain chat, or a new schedule from chat mode, is a plain-chat schedule.
		const plainChat = req.session ? req.session.projectId === "" : req.plain === true || req.bot !== undefined;
		setPlain(plainChat);
		const ready = (daemons ?? []).filter((d) => d.state.phase === "ready");
		const last = storedDaemon();
		setPlainDaemon(req.session || req.bot ? daemonOf((req.session ?? req.bot)!.id) : (ready.find((d) => d.id === last)?.id ?? ready[0]?.id ?? null));
		const usable = projects.filter((p) => !p.folderMissing);
		const asked = req.session?.projectId || req.projectId;
		setProjectId(asked && usable.some((p) => p.id === asked) ? asked : (usable[0]?.id ?? null));
		setName("");
		setPrompt("");
		setTiming(defaultTiming());
		setHarness(DEFAULT_HARNESS);
		setApproval(DEFAULT_APPROVAL);
		// Only on opening.
	}, [req.seq, req.open]);

	const sessionId = editing ? editing.sessionId : req.session?.id;
	const toChat = sessionId !== undefined && !routine;
	const chatName = req.session ? sessionTitle(req.session) : null;
	const set = (change: Partial<Timing>) => setTiming((t) => ({ ...t, ...change }));

	const close = (open: boolean) => {
		if (!open && !saving) setRequest({ ...request, open: false });
	};

	const save = async () => {
		const trigger = triggerOf(timing);
		if ("error" in trigger) {
			setError(trigger.error);
			return;
		}
		if (!prompt.trim()) {
			setError(routine ? "Write what it should do." : "Write the prompt to send.");
			return;
		}
		if (plain ? !plainDaemon : !projectId) {
			setError(plain ? "No computer is connected." : "Pick a project.");
			return;
		}
		const fields: ScheduleFields = {
			name: name.trim() || undefined,
			prompt,
			// A plain chat runs Claude with web tools only: no agent or approvals to pick.
			harness: toChat || plain ? undefined : harness,
			permissionMode: toChat || plain ? undefined : approval,
			// An edited schedule keeps its timezone: its times are shown, and read, in it.
			timezone: editing ? editing.timezone : localTimezone(),
			...trigger,
		};
		setSaving(true);
		setError(null);
		const res = editing
			? await api.updateSchedule(editing.id, scheduleChanges(editing, fields))
			: req.bot
				? await api.createRoutine(req.bot.id, fields)
				: plain
					? await api.createPlainSchedule(plainDaemon!, fields, sessionId)
					: await api.createSchedule(projectId!, fields, sessionId);
		setSaving(false);
		if (res.ok) setRequest({ ...request, open: false });
		else setError(res.error.message);
	};

	const projectOptions = projects
		.filter((p) => !p.folderMissing || p.id === projectId)
		.map((p) => {
			const where = daemonLabels?.get(daemonOf(p.id));
			return { value: p.id, label: where ? `${p.name} · ${where}` : p.name };
		});
	const project = projects.find((p) => p.id === projectId);
	const computerName = plainDaemon ? (daemons?.find((d) => d.id === plainDaemon)?.label ?? null) : null;

	return (
		<Dialog open={req.open} onOpenChange={close}>
			<DialogContent className="max-w-lg" showCloseButton={false}>
				<DialogHeader>
					<DialogTitle className="text-subtitle">{routine ? (editing ? "Edit routine" : "New routine") : editing ? "Edit schedule" : toChat ? "Schedule a follow-up" : "New schedule"}</DialogTitle>
					<DialogDescription className="sr-only">A prompt to send on a timetable, and what it runs with.</DialogDescription>
				</DialogHeader>
				<form
					className="flex flex-col gap-4"
					onSubmit={(e) => {
						e.preventDefault();
						void save();
					}}
				>
					{routine ? (
						<p className="m-0 text-body text-muted-foreground">{req.bot?.name ?? "The bot"} does this in the background each time, and tells you the result in its chat.</p>
					) : toChat ? (
						<p className="m-0 text-body text-muted-foreground">
							Sends to <span className="text-foreground">{chatName ?? "its chat"}</span>
							{project ? ` in ${project.name}` : plain && computerName ? ` on ${computerName}` : null}.
						</p>
					) : plain ? (
						editing || readyDaemons.length <= 1 ? (
							<p className="m-0 text-body text-muted-foreground">
								Starts a new plain chat each time{computerName && (editing || (daemons?.length ?? 0) > 1) ? ` on ${computerName}` : ""}: Claude with web search, no project.
							</p>
						) : (
							<Field label="Computer">
								<Select
									value={plainDaemon}
									options={readyDaemons.map((d) => ({ value: d.id, label: d.label }))}
									onValueChange={setPlainDaemon}
									label="Computer"
									disabled={saving}
									className="self-start"
								/>
							</Field>
						)
					) : editing ? (
						<p className="m-0 text-body text-muted-foreground">
							Starts a new chat in <span className="text-foreground">{project?.name ?? "its project"}</span> each time.
						</p>
					) : (
						<Field label="Project">
							<Select
								value={projectId}
								options={projectOptions}
								onValueChange={setProjectId}
								label="Project"
								placeholder="No projects yet"
								disabled={saving}
								className="self-start"
							/>
						</Field>
					)}

					<Field label={routine ? "What to do" : "Prompt"} htmlFor={ids.prompt}>
						<textarea
							id={ids.prompt}
							value={prompt}
							disabled={saving}
							onChange={(e) => setPrompt(e.target.value)}
							placeholder={routine ? "Look for new reviews of the dishwashers we compared, and tell me if any changes the pick" : toChat ? "Any news on this?" : plain ? "Give me a short briefing on today's tech news" : "Triage the open pull requests and summarise what needs me"}
							className={TEXTAREA}
							autoFocus
						/>
					</Field>

					<div className="flex flex-wrap items-start gap-3">
						<Field label="Repeat">
							<Select
								value={timing.repeat}
								options={(Object.keys(REPEAT_LABELS) as Repeat[]).map((r) => ({ value: r, label: REPEAT_LABELS[r] }))}
								onValueChange={(r) => setTiming((t) => withRepeat(t, r as Repeat))}
								label="Repeat"
								disabled={saving}
							/>
						</Field>
						{timing.repeat === "weekly" ? (
							<Field label="On">
								<Select
									value={String(timing.weekday)}
									options={WEEKDAYS.map((d, i) => ({ value: String(i), label: d }))}
									onValueChange={(d) => set({ weekday: Number(d) })}
									label="Day"
									disabled={saving}
								/>
							</Field>
						) : null}
						{timing.repeat === "once" ? (
							<Field label="Date" htmlFor={ids.date}>
								<Input id={ids.date} type="date" value={timing.date} disabled={saving} onChange={(e) => set({ date: e.target.value })} className="h-7 w-auto tabular-nums" />
							</Field>
						) : null}
						{timing.repeat === "once" || timing.repeat === "daily" || timing.repeat === "weekdays" || timing.repeat === "weekly" ? (
							<Field label="Time" htmlFor={ids.time}>
								<Input id={ids.time} type="time" value={timing.time} disabled={saving} onChange={(e) => set({ time: e.target.value })} className="h-7 w-auto tabular-nums" />
							</Field>
						) : null}
						{timing.repeat === "hourly" ? (
							<Field label="Minute past the hour" htmlFor={ids.minute}>
								<Input
									id={ids.minute}
									type="number"
									min={0}
									max={59}
									value={timing.minute}
									disabled={saving}
									onChange={(e) => set({ minute: e.target.value === "" ? Number.NaN : Number(e.target.value) })}
									className="h-7 w-20 tabular-nums"
								/>
							</Field>
						) : null}
						{timing.repeat === "custom" ? (
							<Field label="Cron (minute hour day month weekday)" htmlFor={ids.cron} className="flex-1">
								<Input
									id={ids.cron}
									value={timing.cron}
									disabled={saving}
									onChange={(e) => set({ cron: e.target.value })}
									placeholder="*/30 9-17 * * 1-5"
									spellCheck={false}
									autoComplete="off"
									className="h-7 font-mono"
								/>
							</Field>
						) : null}
					</div>
					{editing && timing.repeat !== "once" && editing.timezone !== localTimezone() ? (
						<p className="-mt-2 m-0 text-label text-muted-foreground">Times are in {editing.timezone}.</p>
					) : null}

					{toChat || plain ? null : (
						<div className="flex flex-wrap items-start gap-3">
							<Field label="Agent">
								<Select
									value={harness}
									options={HARNESSES.filter((h) => h.available).map((h) => ({ value: h.id, label: h.name }))}
									onValueChange={setHarness}
									label="Agent"
									disabled={saving}
								/>
							</Field>
							<Field label="Approvals">
								<Select
									value={approval}
									options={[
										// Only a schedule made without one (over the API) has none.
										...(editing && !editing.permissionMode ? [{ value: "", label: "Agent's default" }] : []),
										...APPROVAL_MODES.map((m) => ({ value: m, label: APPROVAL_MODE_LABELS[m] })),
									]}
									onValueChange={setApproval}
									label="Approvals"
									disabled={saving}
								/>
							</Field>
						</div>
					)}
					{!toChat && !plain && approval === "default" ? (
						<p className="-mt-2 m-0 text-label text-muted-foreground">Runs stop at the first approval prompt until you answer it.</p>
					) : null}

					<Field label="Name" htmlFor={ids.name}>
						<Input
							id={ids.name}
							value={name}
							disabled={saving}
							onChange={(e) => setName(e.target.value)}
							placeholder={routine ? "Named after what it does" : "Named after the prompt"}
							maxLength={100}
							autoComplete="off"
						/>
					</Field>

					<DialogFooter className="flex-row items-center justify-end gap-2">
						{error ? (
							<p role="alert" className="m-0 mr-auto min-w-0 text-label text-destructive">
								{error}
							</p>
						) : null}
						<Button type="button" variant="secondary" disabled={saving} onClick={() => close(false)}>
							Cancel
						</Button>
						<Button type="submit" disabled={saving || (!editing && (plain ? !plainDaemon : !projectId))}>
							{saving ? "Saving…" : editing ? "Save" : routine ? "Add routine" : "Schedule"}
						</Button>
					</DialogFooter>
				</form>
			</DialogContent>
		</Dialog>
	);
}
