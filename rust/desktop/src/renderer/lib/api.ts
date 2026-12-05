import type { ApiErrorBody, ConversationSnapshot, Project, ProjectSummary, SessionView } from "../../shared/bridge";
import { getBridge } from "../bridge";

export type ApiResult<T> = { ok: true; data: T } | { ok: false; status: number; error: ApiErrorBody };

async function call<T>(method: "GET" | "POST" | "DELETE", path: string, body?: unknown): Promise<ApiResult<T>> {
	const res = await getBridge().request<T | ApiErrorBody>({ method, path, body });
	if (res.ok) return { ok: true, data: (res.body ?? {}) as T };
	const error = (res.body as ApiErrorBody | null) ?? {
		error: "unknown",
		code: "EMPTY_RESPONSE",
		message: `The daemon answered ${res.status} without a body.`,
	};
	return { ok: false, status: res.status, error };
}

const projectPath = (id: string) => `/api/v1/projects/${encodeURIComponent(id)}`;
const sessionPath = (id: string) => `/api/v1/sessions/${encodeURIComponent(id)}`;

export const api = {
	listProjects: () => call<{ projects: ProjectSummary[] }>("GET", "/api/v1/projects"),
	getProject: (id: string) => call<{ status: "ok" | "degraded"; project: Project }>("GET", projectPath(id)),
	addProject: (path: string) => call<{ project: Project }>("POST", "/api/v1/projects", { path }),
	removeProject: (id: string) => call<{ projectId: string; removedStorageDir: boolean }>("DELETE", projectPath(id)),

	listSessions: (projectId: string) => call<{ sessions: SessionView[] }>("GET", `/api/v1/sessions?project=${encodeURIComponent(projectId)}`),
	getSession: (id: string) => call<{ session: SessionView }>("GET", sessionPath(id)),
	createSession: (projectId: string, prompt: string) =>
		call<{ session: SessionView }>("POST", "/api/v1/sessions", { projectId, prompt, harness: "claude-code", mode: "chat" }),
	endSession: (id: string) => call<{ ok: boolean; sessionId: string }>("DELETE", sessionPath(id)),
	getConversation: (id: string) => call<ConversationSnapshot>("GET", `${sessionPath(id)}/conversation`),
	sendMessage: (id: string, text: string, clientMessageId: string) =>
		call<{ duplicate: boolean; turnId: string; state: string }>("POST", `${sessionPath(id)}/conversation/messages`, { text, clientMessageId }),
	interrupt: (id: string) => call<unknown>("POST", `${sessionPath(id)}/conversation/interrupt`),
	resolveApproval: (id: string, requestId: string, decisionId: string) =>
		call<unknown>("POST", `${sessionPath(id)}/conversation/approvals/${encodeURIComponent(requestId)}/resolve`, { decisionId }),
};

/** The error's message plus the daemon's suggested fix, when it gave one. */
export function describeError(error: ApiErrorBody): { message: string; fix?: string } {
	const fix = typeof error.details?.suggestedFix === "string" ? error.details.suggestedFix : undefined;
	return { message: error.message, fix };
}
