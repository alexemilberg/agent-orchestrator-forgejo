import type {
	AgentAccount,
	ApiErrorBody,
	ConversationSkillsResponse,
	DirListing,
	ConversationSnapshot,
	FileDiffResponse,
	ImageContent,
	ModelsResponse,
	Project,
	ProjectSummary,
	SessionView,
	TurnSettings,
} from "../../shared/bridge";
import { getBridge } from "../bridge";

export type ApiResult<T> = { ok: true; data: T } | { ok: false; status: number; error: ApiErrorBody };

/** What a new chat starts with (the Go spawn request's names). */
export interface StartSettings {
	model?: string;
	permissionMode?: string;
	planMode?: boolean;
}

async function call<T>(method: "GET" | "POST" | "PATCH" | "DELETE", path: string, body?: unknown): Promise<ApiResult<T>> {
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
	addProject: (path: string, extra: { name?: string; clonePreparationId?: string } = {}) => call<{ project: Project }>("POST", "/api/v1/projects", { path, ...extra }),
	/** Drops a prepared clone that was not registered: the daemon removes the checkout. */
	cleanupClone: (path: string, preparationId: string) => call<null>("POST", "/api/v1/projects/clone/cleanup", { path, preparationId }),
	/** The subfolders of a folder on the daemon's machine; its home folder without `path`. */
	listDirs: (path?: string) => call<DirListing>("GET", `/api/v1/fs/dirs${path ? `?path=${encodeURIComponent(path)}` : ""}`),
	removeProject: (id: string) => call<{ projectId: string; removedStorageDir: boolean }>("DELETE", projectPath(id)),

	listAllSessions: () => call<{ sessions: SessionView[] }>("GET", "/api/v1/sessions"),
	listSessions: (projectId: string) => call<{ sessions: SessionView[] }>("GET", `/api/v1/sessions?project=${encodeURIComponent(projectId)}`),
	getSession: (id: string) => call<{ session: SessionView }>("GET", sessionPath(id)),
	createSession: (projectId: string, prompt: string, settings: StartSettings = {}, harness = "claude-code") =>
		call<{ session: SessionView }>("POST", "/api/v1/sessions", { projectId, prompt, harness, mode: "chat", ...settings }),
	/** `refresh` asks Claude Code again unless the daemon's reading is seconds old. */
	listAgentAccounts: (refresh = false) => call<{ accounts: AgentAccount[] }>("GET", `/api/v1/agents/accounts${refresh ? "?refresh=true" : ""}`),
	getAgentModels: (agent: string) => call<ModelsResponse>("GET", `/api/v1/agents/${encodeURIComponent(agent)}/models`),
	getSessionModels: (id: string) => call<ModelsResponse>("GET", `${sessionPath(id)}/conversation/models`),
	/** The slash commands a new chat with `agent` in the project will likely be offered. */
	getAgentSkills: (agent: string, projectId: string) =>
		call<ConversationSkillsResponse>("GET", `/api/v1/agents/${encodeURIComponent(agent)}/skills?projectId=${encodeURIComponent(projectId)}`),
	getSessionSkills: (id: string) => call<ConversationSkillsResponse>("GET", `${sessionPath(id)}/conversation/skills`),
	setSessionSettings: (id: string, settings: TurnSettings) => call<TurnSettings>("PATCH", `${sessionPath(id)}/conversation/settings`, settings),
	/** Marks the chat done (`true`) or reopens it. */
	setDone: (id: string, done: boolean) => call<{ session: SessionView }>(done ? "POST" : "DELETE", `${sessionPath(id)}/done`),
	endSession: (id: string) => call<{ ok: boolean; sessionId: string }>("DELETE", sessionPath(id)),
	getConversation: (id: string) => call<ConversationSnapshot>("GET", `${sessionPath(id)}/conversation`),
	/** One file's edits; `turnId` limits them to that turn. */
	getFileDiff: (id: string, path: string, turnId?: string) =>
		call<FileDiffResponse>("GET", `${sessionPath(id)}/conversation/file-diff?path=${encodeURIComponent(path)}${turnId ? `&turnId=${encodeURIComponent(turnId)}` : ""}`),
	sendMessage: (id: string, text: string, clientMessageId: string, attachments: ImageContent[] = []) =>
		call<{ duplicate: boolean; turnId: string; state: string }>("POST", `${sessionPath(id)}/conversation/messages`, { text, clientMessageId, attachments }),
	/** One image a message carries (`index` from 0). */
	getMessageImage: (id: string, messageId: string, index: number) =>
		call<ImageContent>("GET", `${sessionPath(id)}/conversation/messages/${encodeURIComponent(messageId)}/images/${index}`),
	interrupt: (id: string) => call<unknown>("POST", `${sessionPath(id)}/conversation/interrupt`),
	resolveApproval: (id: string, requestId: string, decisionId: string) =>
		call<unknown>("POST", `${sessionPath(id)}/conversation/approvals/${encodeURIComponent(requestId)}/resolve`, { decisionId }),
};

/** The error's message plus the daemon's suggested fix, when it gave one. */
export function describeError(error: ApiErrorBody): { message: string; fix?: string } {
	const fix = typeof error.details?.suggestedFix === "string" ? error.details.suggestedFix : undefined;
	return { message: error.message, fix };
}
