// Scheduled prompts (the daemon's `/api/v1/schedules`, see rust/README.md →
// Schedules): the shapes, and the plain logic behind the Schedules page and
// the schedule dialog. The dialog offers a few common timetables and writes
// them as cron; any other cron expression is shown and edited as is.

import type { AppMode } from "./app-mode";

/** A schedule as the daemon sends it; ids (its own, project and chat) qualified by the app. */
export interface Schedule {
	id: string;
	/** `chat`: it starts (or sends to) plain chats. `bot`: a routine of the bot `sessionId`. Neither has a project (`projectId` is ""). */
	kind?: "chat" | "code" | "bot";
	projectId: string;
	name: string;
	prompt: string;
	harness?: string;
	model?: string;
	permissionMode?: string;
	planMode: boolean;
	/** Five fields (minute hour day month weekday), read in `timezone`. Set, or `runAt` is. */
	cron?: string;
	runAt?: string;
	timezone: string;
	/** Sends to this chat instead of starting a new one. */
	sessionId?: string;
	enabled: boolean;
	nextRunAt?: string;
	lastRunAt?: string;
	createdAt: string;
	updatedAt: string;
}

/** A schedule of plain chats (no project). */
export function isPlainSchedule(s: Pick<Schedule, "kind" | "projectId">): boolean {
	return s.kind === "chat" || (s.projectId === "" && !isRoutine(s));
}

/** A bot's routine: each run is one of its background tasks. */
export function isRoutine(s: Pick<Schedule, "kind">): boolean {
	return s.kind === "bot";
}

/** The schedules a mode lists: plain-chat ones in chat mode, bots' routines in bots mode, the rest in code mode. */
export function schedulesFor<S extends Pick<Schedule, "kind" | "projectId">>(mode: AppMode, schedules: S[]): S[] {
	return schedules.filter((s) => (isRoutine(s) ? mode === "bots" : mode === (isPlainSchedule(s) ? "chat" : "code")));
}

export interface ScheduleRun {
	id: number;
	scheduleId: string;
	status: "started" | "skipped" | "failed";
	sessionId?: string;
	dueAt: string;
	firedAt: string;
	note?: string;
}

/** What the dialog sends: the fields of `POST /schedules` but `projectId` and `sessionId`. */
export interface ScheduleFields {
	name?: string;
	prompt: string;
	harness?: string;
	permissionMode?: string;
	cron?: string;
	runAt?: string;
	timezone: string;
}

export type Repeat = "once" | "hourly" | "daily" | "weekdays" | "weekly" | "custom";

export const REPEAT_LABELS: Record<Repeat, string> = {
	once: "Once",
	hourly: "Every hour",
	daily: "Every day",
	weekdays: "Weekdays",
	weekly: "Every week",
	custom: "Custom (cron)",
};

/** The dialog's timetable fields. Times and dates are local wall-clock values. */
export interface Timing {
	repeat: Repeat;
	/** `HH:MM`, for once, daily, weekdays and weekly. */
	time: string;
	/** `YYYY-MM-DD`, for once. */
	date: string;
	/** 0 (Sunday) to 6, for weekly. */
	weekday: number;
	/** Minute past the hour, for hourly. */
	minute: number;
	/** The expression, for custom. */
	cron: string;
}

export const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"] as const;

/** The computer's IANA timezone: what a new schedule's times are read in. */
export function localTimezone(): string {
	return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
}

const pad = (n: number) => String(n).padStart(2, "0");

function localDate(d: Date): string {
	return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

function localTime(d: Date): string {
	return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function nextHour(now: Date): Date {
	const at = new Date(now);
	at.setHours(at.getHours() + 1, 0, 0, 0);
	return at;
}

/** A new schedule's timetable: every weekday at 09:00. */
export function defaultTiming(now: Date = new Date()): Timing {
	return { repeat: "weekdays", time: "09:00", date: localDate(nextHour(now)), weekday: 1, minute: 0, cron: "0 9 * * 1-5" };
}

/** `t` with another repeat. Once keeps the date and time if they are still ahead, else starts at the next whole hour. */
export function withRepeat(t: Timing, repeat: Repeat, now: Date = new Date()): Timing {
	const next = { ...t, repeat };
	if (repeat !== "once" || t.repeat === "once") return next;
	const trigger = triggerOf(next);
	if ("runAt" in trigger && new Date(trigger.runAt) > now) return next;
	const at = nextHour(now);
	return { ...next, date: localDate(at), time: localTime(at) };
}

function parseTime(time: string): { h: number; m: number } | null {
	const match = /^(\d{1,2}):(\d{2})$/.exec(time.trim());
	if (!match) return null;
	const h = Number(match[1]);
	const m = Number(match[2]);
	return h < 24 && m < 60 ? { h, m } : null;
}

/** The trigger for a timetable: a cron expression, or a time to run once (UTC ISO); or why it is not one. */
export function triggerOf(t: Timing): { cron: string } | { runAt: string } | { error: string } {
	if (t.repeat === "custom") {
		const cron = t.cron.trim().replace(/\s+/g, " ");
		return cron.split(" ").length === 5 ? { cron } : { error: "A cron expression has five fields: minute hour day month weekday." };
	}
	if (t.repeat === "hourly") {
		return Number.isInteger(t.minute) && t.minute >= 0 && t.minute < 60 ? { cron: `${t.minute} * * * *` } : { error: "Pick a minute from 0 to 59." };
	}
	const time = parseTime(t.time);
	if (!time) return { error: "Pick a time." };
	switch (t.repeat) {
		case "daily":
			return { cron: `${time.m} ${time.h} * * *` };
		case "weekdays":
			return { cron: `${time.m} ${time.h} * * 1-5` };
		case "weekly":
			return { cron: `${time.m} ${time.h} * * ${t.weekday}` };
		case "once": {
			const date = /^(\d{4})-(\d{2})-(\d{2})$/.exec(t.date);
			if (!date) return { error: "Pick a date." };
			const at = new Date(Number(date[1]), Number(date[2]) - 1, Number(date[3]), time.h, time.m);
			return Number.isNaN(at.getTime()) ? { error: "Pick a date." } : { runAt: at.toISOString() };
		}
	}
}

const NUMBER = /^\d{1,2}$/;

/** A schedule's trigger as the dialog's fields: one of the common timetables, or custom. */
export function timingOf(s: Pick<Schedule, "cron" | "runAt">, now: Date = new Date()): Timing {
	const base = defaultTiming(now);
	if (s.runAt) {
		const at = new Date(s.runAt);
		return { ...base, repeat: "once", date: localDate(at), time: localTime(at) };
	}
	const cron = (s.cron ?? "").trim();
	const [minute, hour, day, month, weekday, ...rest] = cron.split(/\s+/);
	const custom: Timing = { ...base, repeat: "custom", cron };
	if (rest.length > 0 || !NUMBER.test(minute ?? "") || day !== "*" || month !== "*") return custom;
	const m = Number(minute);
	if (hour === "*" && weekday === "*") return { ...base, repeat: "hourly", minute: m, cron };
	if (!NUMBER.test(hour ?? "")) return custom;
	const time = `${pad(Number(hour))}:${pad(m)}`;
	if (weekday === "*") return { ...base, repeat: "daily", time, cron };
	if (weekday === "1-5") return { ...base, repeat: "weekdays", time, cron };
	if (/^[0-6]$/.test(weekday ?? "")) return { ...base, repeat: "weekly", time, weekday: Number(weekday), cron };
	return custom;
}

function clock(h: number, m: number, locale?: string): string {
	return new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" }).format(new Date(2000, 0, 1, h, m));
}

/**
 * When a schedule runs, in words: "Weekdays at 09:00", "Once, Mon 21 Dec at
 * 15:00". A cron expression it cannot put in words comes back as `cron` for
 * the caller to show as code.
 */
export function describeTrigger(s: Pick<Schedule, "cron" | "runAt">, now: Date = new Date(), locale?: string): { text: string; cron?: string } {
	if (s.runAt) return { text: `Once, ${formatWhen(s.runAt, now, locale)}` };
	const t = timingOf(s);
	const time = parseTime(t.time);
	const at = time ? clock(time.h, time.m, locale) : t.time;
	switch (t.repeat) {
		case "hourly":
			return { text: t.minute === 0 ? "Every hour" : `Every hour at :${pad(t.minute)}` };
		case "daily":
			return { text: `Every day at ${at}` };
		case "weekdays":
			return { text: `Weekdays at ${at}` };
		case "weekly":
			return { text: `${WEEKDAYS[t.weekday]}s at ${at}` };
		default:
			return { text: "Custom", cron: s.cron };
	}
}

/**
 * A time near `now`, compactly: "Today 09:00", "Tomorrow 09:00", "Mon 09:00"
 * within the week ahead, else "Mon 21 Dec, 09:00" (with the year when it is
 * not this one).
 */
export function formatWhen(iso: string, now: Date, locale?: string): string {
	const at = new Date(iso);
	const time = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" }).format(at);
	const startOf = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
	const days = Math.round((startOf(at) - startOf(now)) / 86_400_000);
	if (days === 0) return `Today ${time}`;
	if (days === 1) return `Tomorrow ${time}`;
	if (days > 1 && days < 7) return `${new Intl.DateTimeFormat(locale, { weekday: "short" }).format(at)} ${time}`;
	const date = new Intl.DateTimeFormat(locale, {
		weekday: "short",
		day: "numeric",
		month: "short",
		...(at.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
	}).format(at);
	return `${date}, ${time}`;
}

/** Whether a one-off's time has passed: only a new time can turn it back on. */
export function isOver(s: Pick<Schedule, "enabled" | "runAt">, now: Date): boolean {
	return !s.enabled && s.runAt !== undefined && new Date(s.runAt) <= now;
}

/** What the list says about a schedule's next run. `lastRun` is its latest run, skipped ones included. */
export function nextRunLabel(s: Pick<Schedule, "enabled" | "nextRunAt" | "runAt">, lastRun: Pick<ScheduleRun, "status"> | undefined, now: Date, locale?: string): string {
	if (s.enabled && s.nextRunAt) return formatWhen(s.nextRunAt, now, locale);
	if (!isOver(s, now) || !lastRun) return "Off";
	return lastRun.status === "skipped" ? "Skipped" : lastRun.status === "failed" ? "Failed" : "Done";
}

/** The agent the daemon runs when a schedule names none. */
export const DEFAULT_HARNESS = "claude-code";

/** The fields that changed between a schedule and the dialog's values, for `PATCH`. */
export function scheduleChanges(before: Schedule, after: ScheduleFields): Partial<ScheduleFields> {
	const changes: Partial<ScheduleFields> = {};
	if ((after.name ?? "") !== before.name && after.name) changes.name = after.name;
	if (after.prompt !== before.prompt) changes.prompt = after.prompt;
	// A schedule with no agent of its own runs the default one, which is what the dialog shows.
	if (after.harness !== undefined && after.harness !== (before.harness || DEFAULT_HARNESS)) changes.harness = after.harness;
	if (after.permissionMode !== undefined && after.permissionMode !== (before.permissionMode ?? "")) changes.permissionMode = after.permissionMode;
	if (after.cron !== undefined && after.cron !== before.cron) changes.cron = after.cron;
	if (after.runAt !== undefined && (!before.runAt || new Date(after.runAt).getTime() !== new Date(before.runAt).getTime())) changes.runAt = after.runAt;
	if (after.timezone !== before.timezone) changes.timezone = after.timezone;
	return changes;
}
