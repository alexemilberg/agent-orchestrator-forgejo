// The preview bridge's schedules (see bridge.ts): `/api/v1/schedules` in
// memory, seeded with a few for the first daemon's projects. Runs start no
// chat; they are recorded only.

import type { DaemonRequest, DaemonResponse } from "../shared/bridge";
import { isOver, type Schedule, type ScheduleRun } from "./lib/schedules";

type Emit = (type: string, projectId: string) => void;

const reply = (status: number, body: unknown): DaemonResponse => ({ status, ok: status < 400, body });

/** The next whole hour from now plus `hours`. */
function hoursAhead(hours: number): string {
	const at = new Date();
	at.setHours(at.getHours() + hours, 0, 0, 0);
	return at.toISOString();
}

export function createPreviewSchedules(emit: Emit, projectIds: string[], botRoutines = false) {
	const schedules = new Map<string, Schedule>();
	const runs = new Map<string, ScheduleRun[]>();
	let n = 0;
	let runIds = 0;
	const now = () => new Date().toISOString();
	const add = (s: Partial<Schedule> & Pick<Schedule, "projectId" | "name" | "prompt">) => {
		const id = `sched-${++n}`;
		schedules.set(id, { id, planMode: false, timezone: "Europe/Stockholm", enabled: true, createdAt: now(), updatedAt: now(), ...s });
		return id;
	};

	const [first, second] = projectIds;
	if (first) {
		const triage = add({ projectId: first, name: "Morning triage", prompt: "Triage the open pull requests and summarise what needs me.", cron: "0 9 * * 1-5", permissionMode: "auto", nextRunAt: hoursAhead(14), lastRunAt: hoursAhead(-10) });
		runs.set(triage, [{ id: ++runIds, scheduleId: triage, status: "started", sessionId: "agent-orches-1", dueAt: hoursAhead(-10), firedAt: hoursAhead(-10) }]);
		const deps = add({ projectId: first, name: "Dependency check", prompt: "Look for outdated dependencies and open a PR for safe bumps.", cron: "30 6 * * 1", permissionMode: "auto", nextRunAt: hoursAhead(40), lastRunAt: hoursAhead(-128) });
		runs.set(deps, [{ id: ++runIds, scheduleId: deps, status: "failed", dueAt: hoursAhead(-128), firedAt: hoursAhead(-128), note: "The project folder is missing." }]);
		add({ projectId: first, name: "Nightly flaky-test hunt", prompt: "Run the test suite three times and report flaky tests.", cron: "*/30 1-4 * * *", enabled: false });
		const missed = add({ projectId: first, name: "Release notes", prompt: "Draft the release notes.", runAt: hoursAhead(-9), enabled: false });
		runs.set(missed, [{ id: ++runIds, scheduleId: missed, status: "skipped", dueAt: hoursAhead(-9), firedAt: hoursAhead(-1), note: "Missed: the daemon was not running when this run was due." }]);
	}
	if (second) add({ projectId: second, name: "Check the deploy", prompt: "Is the deploy from this afternoon healthy?", runAt: hoursAhead(3), nextRunAt: hoursAhead(3), permissionMode: "default" });

	// The seeded bot's (see preview-bots.ts).
	if (first && botRoutines) add({ projectId: "", kind: "bot", sessionId: "bot-1", name: "Morning briefing", prompt: "What happened overnight in home appliances, in five lines with links.", cron: "0 8 * * 1-5", nextRunAt: hoursAhead(9), lastRunAt: hoursAhead(-15) });

	const changed = (s: Schedule, type = "schedule_updated") => emit(type, s.projectId);

	return {
		handle(req: DaemonRequest): DaemonResponse | null {
			const [path] = req.path.split("?");
			if (!path.startsWith("/api/v1/schedules")) return null;
			const [, , , , id, action] = path.split("/");
			if (!id) {
				if (req.method === "GET") return reply(200, { schedules: [...schedules.values()] });
				const body = (req.body ?? {}) as Partial<Schedule>;
				const at = body.runAt ?? hoursAhead(24);
				const sid = add({ ...body, projectId: body.projectId ?? "", name: body.name || (body.prompt ?? "").split("\n")[0].slice(0, 60), prompt: body.prompt ?? "", nextRunAt: at });
				const s = schedules.get(sid)!;
				changed(s, "schedule_created");
				return reply(201, { schedule: s });
			}
			const s = schedules.get(decodeURIComponent(id));
			if (!s) return reply(404, { error: "not_found", code: "SCHEDULE_NOT_FOUND", message: "Unknown schedule" });
			if (action === "runs") return reply(200, { runs: [...(runs.get(s.id) ?? [])].reverse() });
			if (action === "run") {
				const run: ScheduleRun = { id: ++runIds, scheduleId: s.id, status: "started", dueAt: now(), firedAt: now() };
				runs.set(s.id, [...(runs.get(s.id) ?? []), run]);
				s.lastRunAt = run.firedAt;
				emit("schedule_run", s.projectId);
				return reply(202, { run });
			}
			if (req.method === "DELETE") {
				schedules.delete(s.id);
				runs.delete(s.id);
				changed(s, "schedule_deleted");
				return reply(204, null);
			}
			if (req.method === "PATCH") {
				const patch = (req.body ?? {}) as Partial<Schedule>;
				const wasOver = isOver(s, new Date());
				Object.assign(s, patch, { updatedAt: now() });
				if (patch.cron) s.runAt = undefined;
				if (patch.runAt) s.cron = undefined;
				if (patch.enabled === undefined && (patch.cron || patch.runAt) && wasOver) s.enabled = true;
				s.nextRunAt = s.enabled ? (s.runAt ?? s.nextRunAt ?? hoursAhead(24)) : undefined;
				changed(s);
				return reply(200, { schedule: s });
			}
			return reply(200, { schedule: s });
		},
	};
}
