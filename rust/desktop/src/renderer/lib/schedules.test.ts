import { describe, expect, it } from "vitest";
import { defaultTiming, describeTrigger, formatWhen, nextRunLabel, scheduleChanges, timingOf, triggerOf, type Schedule, type Timing } from "./schedules";

// Local wall-clock dates, so the tests hold in any timezone.
const NOW = new Date(2026, 11, 20, 12, 0); // Sunday 20 Dec 2026, 12:00
const timing = (t: Partial<Timing>): Timing => ({ ...defaultTiming(NOW), ...t });

describe("triggerOf", () => {
	it("writes the common timetables as cron", () => {
		expect(triggerOf(timing({ repeat: "daily", time: "09:30" }))).toEqual({ cron: "30 9 * * *" });
		expect(triggerOf(timing({ repeat: "weekdays", time: "08:05" }))).toEqual({ cron: "5 8 * * 1-5" });
		expect(triggerOf(timing({ repeat: "weekly", time: "17:00", weekday: 5 }))).toEqual({ cron: "0 17 * * 5" });
		expect(triggerOf(timing({ repeat: "hourly", minute: 15 }))).toEqual({ cron: "15 * * * *" });
		expect(triggerOf(timing({ repeat: "custom", cron: "  */10   *  * * * " }))).toEqual({ cron: "*/10 * * * *" });
	});

	it("turns a local date and time into one instant", () => {
		const t = triggerOf(timing({ repeat: "once", date: "2026-12-21", time: "15:00" }));
		expect(t).toEqual({ runAt: new Date(2026, 11, 21, 15, 0).toISOString() });
	});

	it("says what is missing", () => {
		expect(triggerOf(timing({ repeat: "daily", time: "" }))).toHaveProperty("error");
		expect(triggerOf(timing({ repeat: "daily", time: "25:00" }))).toHaveProperty("error");
		expect(triggerOf(timing({ repeat: "once", date: "" }))).toHaveProperty("error");
		expect(triggerOf(timing({ repeat: "hourly", minute: 60 }))).toHaveProperty("error");
		expect(triggerOf(timing({ repeat: "custom", cron: "0 9 * *" }))).toHaveProperty("error");
	});
});

describe("timingOf", () => {
	it("reads back what triggerOf writes", () => {
		for (const t of [
			timing({ repeat: "daily", time: "09:30" }),
			timing({ repeat: "weekdays", time: "08:05" }),
			timing({ repeat: "weekly", time: "17:00", weekday: 0 }),
			timing({ repeat: "hourly", minute: 45 }),
		]) {
			const trigger = triggerOf(t) as { cron: string };
			const back = timingOf(trigger, NOW);
			expect(back.repeat).toBe(t.repeat);
			expect(triggerOf(back)).toEqual(trigger);
		}
		const once = triggerOf(timing({ repeat: "once", date: "2027-01-02", time: "07:15" })) as { runAt: string };
		expect(timingOf(once, NOW)).toMatchObject({ repeat: "once", date: "2027-01-02", time: "07:15" });
	});

	it("keeps any other expression as custom", () => {
		for (const cron of ["*/5 * * * *", "0 9 1 * *", "0 9 * * 1,3", "0 9-17 * * *", "0 0 0 9 * * *"]) {
			expect(timingOf({ cron }, NOW)).toMatchObject({ repeat: "custom", cron });
		}
	});
});

describe("describeTrigger", () => {
	const at = (h: number, m: number) => new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit" }).format(new Date(2000, 0, 1, h, m));

	it("puts the common timetables in words", () => {
		expect(describeTrigger({ cron: "0 9 * * 1-5" }, NOW, "en-GB").text).toBe(`Weekdays at ${at(9, 0)}`);
		expect(describeTrigger({ cron: "30 18 * * *" }, NOW, "en-GB").text).toBe(`Every day at ${at(18, 30)}`);
		expect(describeTrigger({ cron: "0 10 * * 1" }, NOW, "en-GB").text).toBe(`Mondays at ${at(10, 0)}`);
		expect(describeTrigger({ cron: "0 * * * *" }, NOW, "en-GB").text).toBe("Every hour");
		expect(describeTrigger({ cron: "5 * * * *" }, NOW, "en-GB").text).toBe("Every hour at :05");
		expect(describeTrigger({ runAt: new Date(2026, 11, 21, 15, 0).toISOString() }, NOW, "en-GB").text).toBe(`Once, Tomorrow ${at(15, 0)}`);
	});

	it("hands back other expressions to show as code", () => {
		expect(describeTrigger({ cron: "*/5 * * * *" }, NOW, "en-GB")).toEqual({ text: "Custom", cron: "*/5 * * * *" });
	});
});

describe("formatWhen", () => {
	const time = (d: Date) => new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit" }).format(d);

	it("is compact near now", () => {
		const today = new Date(2026, 11, 20, 18, 0);
		const tomorrow = new Date(2026, 11, 21, 9, 0);
		const friday = new Date(2026, 11, 25, 9, 0);
		expect(formatWhen(today.toISOString(), NOW, "en-GB")).toBe(`Today ${time(today)}`);
		expect(formatWhen(tomorrow.toISOString(), NOW, "en-GB")).toBe(`Tomorrow ${time(tomorrow)}`);
		expect(formatWhen(friday.toISOString(), NOW, "en-GB")).toBe(`Fri ${time(friday)}`);
	});

	it("gives the date further out, and the year only when it differs", () => {
		const later = new Date(2026, 11, 30, 9, 0);
		const nextYear = new Date(2027, 0, 30, 9, 0);
		expect(formatWhen(later.toISOString(), NOW, "en-GB")).toMatch(/^Wed 30 Dec, /);
		expect(formatWhen(nextYear.toISOString(), NOW, "en-GB")).toMatch(/2027/);
	});
});

const schedule = (s: Partial<Schedule>): Schedule => ({
	id: "local:s1",
	projectId: "local:orc",
	name: "Triage",
	prompt: "Triage the open PRs",
	planMode: false,
	cron: "0 9 * * 1-5",
	timezone: "Europe/Stockholm",
	enabled: true,
	createdAt: NOW.toISOString(),
	updatedAt: NOW.toISOString(),
	...s,
});

describe("nextRunLabel", () => {
	it("says when, off, or done", () => {
		expect(nextRunLabel(schedule({ nextRunAt: new Date(2026, 11, 21, 9).toISOString() }), NOW, "en-GB")).toMatch(/^Tomorrow /);
		expect(nextRunLabel(schedule({ enabled: false }), NOW)).toBe("Off");
		expect(nextRunLabel(schedule({ cron: undefined, runAt: NOW.toISOString(), lastRunAt: NOW.toISOString(), enabled: false }), NOW)).toBe("Done");
	});
});

describe("scheduleChanges", () => {
	it("sends only what changed", () => {
		const before = schedule({ permissionMode: "auto" });
		expect(scheduleChanges(before, { name: "Triage", prompt: before.prompt, permissionMode: "auto", cron: "0 9 * * 1-5", timezone: "Europe/Stockholm" })).toEqual({});
		expect(scheduleChanges(before, { name: "Morning", prompt: "Hi", permissionMode: "default", cron: "0 8 * * *", timezone: "UTC" })).toEqual({
			name: "Morning",
			prompt: "Hi",
			permissionMode: "default",
			cron: "0 8 * * *",
			timezone: "UTC",
		});
		const runAt = new Date(2026, 11, 22, 9).toISOString();
		expect(scheduleChanges(before, { prompt: before.prompt, permissionMode: "auto", runAt, timezone: "Europe/Stockholm" })).toEqual({ runAt });
	});
});
