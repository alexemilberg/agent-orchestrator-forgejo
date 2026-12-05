import type { ApiErrorBody, Project, ProjectSummary } from "../../shared/bridge";
import { getBridge } from "../bridge";

export type ApiResult<T> = { ok: true; data: T } | { ok: false; status: number; error: ApiErrorBody };

async function call<T>(method: "GET" | "POST" | "DELETE", path: string, body?: unknown): Promise<ApiResult<T>> {
	const res = await getBridge().request<T | ApiErrorBody>({ method, path, body });
	if (res.ok && res.body !== null) return { ok: true, data: res.body as T };
	const error = (res.body as ApiErrorBody | null) ?? {
		error: "unknown",
		code: "EMPTY_RESPONSE",
		message: `The daemon answered ${res.status} without a body.`,
	};
	return { ok: false, status: res.status, error };
}

const projectPath = (id: string) => `/api/v1/projects/${encodeURIComponent(id)}`;

export const api = {
	listProjects: () => call<{ projects: ProjectSummary[] }>("GET", "/api/v1/projects"),
	getProject: (id: string) => call<{ status: "ok" | "degraded"; project: Project }>("GET", projectPath(id)),
	addProject: (path: string) => call<{ project: Project }>("POST", "/api/v1/projects", { path }),
	removeProject: (id: string) => call<{ projectId: string; removedStorageDir: boolean }>("DELETE", projectPath(id)),
};

/** The error's message plus the daemon's suggested fix, when it gave one. */
export function describeError(error: ApiErrorBody): { message: string; fix?: string } {
	const fix = typeof error.details?.suggestedFix === "string" ? error.details.suggestedFix : undefined;
	return { message: error.message, fix };
}
