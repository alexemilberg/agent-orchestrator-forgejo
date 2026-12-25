import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { DaemonRequest, DaemonResponse, OrcBridge } from "../../shared/bridge";
import { api } from "./api";
import { localTimezone } from "./schedules";

/** The bridge's `request` only: records each call and answers from `answer`. */
function installBridge(answer: (daemonId: string, req: DaemonRequest) => DaemonResponse) {
	const calls: [string, DaemonRequest][] = [];
	const bridge = {
		request: async (daemonId: string, req: DaemonRequest) => {
			calls.push([daemonId, req]);
			return answer(daemonId, req);
		},
		getSystemLocale: async () => "sv-SE",
	} as unknown as OrcBridge;
	(globalThis as { window?: unknown }).window = { orc: bridge };
	return calls;
}

const session = (id: string, projectId: string) => ({ id, projectId, displayName: id, status: "idle" });

describe("api across daemons", () => {
	beforeEach(() => {
		(globalThis as { window?: unknown }).window = undefined;
	});
	afterEach(() => {
		delete (globalThis as { window?: unknown }).window;
	});

	it("qualifies what a daemon lists with that daemon's id", async () => {
		const calls = installBridge((daemonId, req) => {
			if (req.path === "/api/v1/projects") return { status: 200, ok: true, body: { projects: [{ id: "orc", name: daemonId }] } };
			return { status: 200, ok: true, body: { sessions: [session("orc-1", "orc")] } };
		});
		const projects = await api.listProjects("srv");
		expect(projects.ok && projects.data.projects.map((p) => p.id)).toEqual(["srv:orc"]);
		const sessions = await api.listAllSessions("local");
		expect(sessions.ok && sessions.data.sessions.map((s) => [s.id, s.projectId])).toEqual([["local:orc-1", "local:orc"]]);
		expect(calls.map(([d]) => d)).toEqual(["srv", "local"]);
	});

	it("routes a qualified id to its daemon with the daemon's own id", async () => {
		const calls = installBridge(() => ({ status: 200, ok: true, body: { session: session("orc-2", "orc"), sessions: [] } }));
		await api.sendMessage("srv:orc-1", "hi", "c1");
		await api.listSessions("box:my project");
		const created = await api.createSession("box:orc", "do it");
		expect(calls).toEqual([
			["srv", { method: "POST", path: "/api/v1/sessions/orc-1/conversation/messages", body: { text: "hi", clientMessageId: "c1", timeZone: localTimezone(), locale: "sv-SE" } }],
			["box", { method: "GET", path: "/api/v1/sessions?project=my%20project", body: undefined }],
			["box", { method: "POST", path: "/api/v1/sessions", body: { projectId: "orc", prompt: "do it", harness: "claude-code", mode: "chat" } }],
		]);
		expect(created.ok && created.data.session.id).toBe("box:orc-2");
	});

	it("does not start a chat whose images an older daemon would drop", async () => {
		const attached = { attachments: [{ mimeType: "image/png", data: "AAAA" }] };
		for (const [features, starts] of [[undefined, false], [["firstMessageAttachments"], true]] as const) {
			const calls = installBridge((_, req) => ({ status: 200, ok: true, body: req.path === "/api/v1/daemon" ? { features } : { session: session("orc-2", "orc") } }));
			for (const res of [await api.createSession("srv:orc", "", {}, "claude-code", attached), await api.createPlainChat("srv", "", {}, attached)]) expect(res.ok).toBe(starts);
			expect(calls.filter(([, req]) => req.method === "POST")).toHaveLength(starts ? 2 : 0);
		}
	});

	it("qualifies the project an already-registered path points at", async () => {
		installBridge(() => ({
			status: 409,
			ok: false,
			body: { error: "conflict", code: "PATH_ALREADY_REGISTERED", message: "taken", details: { existingProjectId: "orc" } },
		}));
		const res = await api.addProject("srv", "/code/orc");
		expect(!res.ok && res.error.details?.existingProjectId).toBe("srv:orc");
	});
});
