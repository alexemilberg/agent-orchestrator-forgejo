import type {
	AgentAccount,
	ApiErrorBody,
	ConversationSkillsResponse,
	DirListing,
	ConversationSnapshot,
	FileDiffResponse,
	ImageContent,
	MessageFile,
	ModelsResponse,
	Project,
	ProjectSummary,
	QuestionAnswers,
	SessionPullRequests,
	SessionView,
	TurnSettings,
	GitCommitDetail,
	WorkspaceFileChange,
	WorkspaceGit,
} from "../../shared/bridge";
import { LOCAL_DAEMON, qualify, splitQualified } from "../../shared/daemon-ids";
import { getBridge } from "../bridge";
import type { Bot, BotFields, BotGrant, BotMemory, BotPlugin, BotTask } from "./bots";
import { localTimezone, type Schedule, type ScheduleFields, type ScheduleRun } from "./schedules";

export type ApiResult<T> = { ok: true; data: T } | { ok: false; status: number; error: ApiErrorBody };

// The app talks to several daemons. Projects and chats are named here by
// qualified ids (`<daemonId>:<id>`, shared/daemon-ids.ts): every call that
// takes one routes to that daemon and sends it the daemon's own id, and every
// project or chat that comes back carries qualified ids again. Calls about a
// daemon as a whole (its project list, its folders) take the daemon's id.

/** What a new chat starts with (the Go spawn request's names). */
export interface StartSettings {
	model?: string;
	permissionMode?: string;
	planMode?: boolean;
}

/** What a message carries besides its text: images, and ids of uploaded files. */
export interface Attached {
	attachments?: ImageContent[];
	files?: string[];
}

type Method = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

async function call<T>(daemonId: string, method: Method, path: string, body?: unknown): Promise<ApiResult<T>> {
	const res = await getBridge().request<T | ApiErrorBody>(daemonId, { method, path, body });
	if (res.ok) return { ok: true, data: (res.body ?? {}) as T };
	const error = (res.body as ApiErrorBody | null) ?? {
		error: "unknown",
		code: "EMPTY_RESPONSE",
		message: `The daemon answered ${res.status} without a body.`,
	};
	return { ok: false, status: res.status, error };
}

/** Maps a successful result's data. */
function map<T, U>(res: ApiResult<T>, f: (data: T) => U): ApiResult<U> {
	return res.ok ? { ok: true, data: f(res.data) } : res;
}

/** The daemon and its own id behind a qualified id; an unqualified one is this computer's. */
function target(qualified: string): { daemonId: string; id: string } {
	return splitQualified(qualified) ?? { daemonId: LOCAL_DAEMON, id: qualified };
}

function qualifyProject<P extends { id: string }>(daemonId: string, project: P): P {
	return { ...project, id: qualify(daemonId, project.id) };
}

function qualifySession(daemonId: string, session: SessionView): SessionView {
	// A plain chat has no project: its empty id stays empty (the chat's own id names its daemon).
	return { ...session, id: qualify(daemonId, session.id), projectId: session.projectId ? qualify(daemonId, session.projectId) : "" };
}

function qualifySchedule(daemonId: string, s: Schedule): Schedule {
	return {
		...s,
		id: qualify(daemonId, s.id),
		// A schedule of plain chats has no project: its empty id stays empty.
		projectId: s.projectId ? qualify(daemonId, s.projectId) : "",
		sessionId: s.sessionId ? qualify(daemonId, s.sessionId) : undefined,
	};
}

function qualifyRun(daemonId: string, r: ScheduleRun): ScheduleRun {
	return { ...r, scheduleId: qualify(daemonId, r.scheduleId), sessionId: r.sessionId ? qualify(daemonId, r.sessionId) : undefined };
}

function qualifyBot(daemonId: string, bot: Bot): Bot {
	return { ...bot, id: qualify(daemonId, bot.id), session: qualifySession(daemonId, bot.session) };
}

function qualifyTask(daemonId: string, task: BotTask): BotTask {
	return { ...task, id: qualify(daemonId, task.id), botId: qualify(daemonId, task.botId), routineId: task.routineId ? qualify(daemonId, task.routineId) : undefined };
}

const botPath = (id: string) => `/api/v1/bots/${encodeURIComponent(id)}`;

const schedulePath = (id: string) => `/api/v1/schedules/${encodeURIComponent(id)}`;

const projectPath = (id: string) => `/api/v1/projects/${encodeURIComponent(id)}`;
const sessionPath = (id: string) => `/api/v1/sessions/${encodeURIComponent(id)}`;

/** A call about one chat: `path` gets the chat's own path. */
function onSession<T>(qualified: string, method: Method, rest: string, body?: unknown): Promise<ApiResult<T>> {
	const { daemonId, id } = target(qualified);
	return call<T>(daemonId, method, `${sessionPath(id)}${rest}`, body);
}

/**
 * An older daemon ignores a first message's images without a word, so ask
 * before starting the chat. Files need no asking: their upload fails there.
 */
async function refuseIgnoredImages(daemonId: string, attached: Attached): Promise<Extract<ApiResult<never>, { ok: false }> | null> {
	if (!attached.attachments?.length) return null;
	const res = await call<DaemonDetails>(daemonId, "GET", "/api/v1/daemon");
	if (!res.ok) return res;
	if (res.data.features?.includes("firstMessageAttachments")) return null;
	const message = "This server's orc is too old to start a chat with images. Update it, or send them in the chat once it has started.";
	return { ok: false, status: 501, error: { error: "not_supported", code: "NOT_SUPPORTED", message } };
}

/** Whose clock and region a message is from: a plain chat's agent is told, and its daemon can be in another country. */
async function sender(): Promise<{ timeZone: string; locale?: string }> {
	const locale = await getBridge()
		.getSystemLocale()
		.catch(() => undefined);
	return { timeZone: localTimezone(), locale };
}

export const api = {
	listProjects: async (daemonId: string) =>
		map(await call<{ projects: ProjectSummary[] }>(daemonId, "GET", "/api/v1/projects"), (d) => ({ projects: (d.projects ?? []).map((p) => qualifyProject(daemonId, p)) })),
	getProject: async (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return map(await call<{ status: "ok" | "degraded"; project: Project }>(daemonId, "GET", projectPath(id)), (d) => ({ ...d, project: qualifyProject(daemonId, d.project) }));
	},
	/** Registers a folder on `daemonId`'s machine. A path already registered answers with that project's qualified id in `details.existingProjectId`. */
	addProject: async (daemonId: string, path: string, extra: { name?: string; clonePreparationId?: string } = {}): Promise<ApiResult<{ project: Project }>> => {
		const res = await call<{ project: Project }>(daemonId, "POST", "/api/v1/projects", { path, ...extra });
		if (res.ok) return { ok: true, data: { project: qualifyProject(daemonId, res.data.project) } };
		const existing = res.error.details?.existingProjectId;
		if (typeof existing !== "string") return res;
		return { ...res, error: { ...res.error, details: { ...res.error.details, existingProjectId: qualify(daemonId, existing) } } };
	},
	/** Drops a prepared clone that was not registered: the daemon removes the checkout. */
	cleanupClone: (daemonId: string, path: string, preparationId: string) => call<null>(daemonId, "POST", "/api/v1/projects/clone/cleanup", { path, preparationId }),
	/** The subfolders of a folder on the daemon's machine; its home folder without `path`. */
	listDirs: (daemonId: string, path?: string) => call<DirListing>(daemonId, "GET", `/api/v1/fs/dirs${path ? `?path=${encodeURIComponent(path)}` : ""}`),
	removeProject: (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return call<{ projectId: string; removedStorageDir: boolean }>(daemonId, "DELETE", projectPath(id));
	},
	/** `GET /api/v1/daemon`. */
	getDaemonDetails: (daemonId: string) => call<DaemonDetails>(daemonId, "GET", "/api/v1/daemon"),

	listAllSessions: async (daemonId: string) =>
		map(await call<{ sessions: SessionView[] }>(daemonId, "GET", "/api/v1/sessions"), (d) => ({ sessions: (d.sessions ?? []).map((s) => qualifySession(daemonId, s)) })),
	listSessions: async (projectId: string) => {
		const { daemonId, id } = target(projectId);
		return map(await call<{ sessions: SessionView[] }>(daemonId, "GET", `/api/v1/sessions?project=${encodeURIComponent(id)}`), (d) => ({
			sessions: (d.sessions ?? []).map((s) => qualifySession(daemonId, s)),
		}));
	},
	getSession: async (qualified: string) => map(await onSession<{ session: SessionView }>(qualified, "GET", ""), (d) => ({ session: qualifySession(target(qualified).daemonId, d.session) })),
	/** Starts a chat in the project, on the project's daemon. */
	createSession: async (projectId: string, prompt: string, settings: StartSettings = {}, harness = "claude-code", attached: Attached = {}) => {
		const { daemonId, id } = target(projectId);
		const refused = await refuseIgnoredImages(daemonId, attached);
		if (refused) return refused;
		return map(await call<{ session: SessionView }>(daemonId, "POST", "/api/v1/sessions", { projectId: id, prompt, harness, mode: "chat", ...settings, ...attached }), (d) => ({
			session: qualifySession(daemonId, d.session),
		}));
	},
	/** Starts a plain chat (no project; it can search and read the web, and read attached files) on `daemonId`'s computer, where it is kept. */
	createPlainChat: async (daemonId: string, prompt: string, settings: Pick<StartSettings, "model"> = {}, attached: Attached = {}) => {
		const refused = await refuseIgnoredImages(daemonId, attached);
		if (refused) return refused;
		return map(await call<{ session: SessionView }>(daemonId, "POST", "/api/v1/sessions", { kind: "chat", prompt, harness: "claude-code", ...settings, ...attached, ...(await sender()) }), (d) => ({
			session: qualifySession(daemonId, d.session),
		}));
	},
	/** `refresh` asks Claude Code again unless the daemon's reading is seconds old. */
	listAgentAccounts: (daemonId: string, refresh = false) => call<{ accounts: AgentAccount[] }>(daemonId, "GET", `/api/v1/agents/accounts${refresh ? "?refresh=true" : ""}`),
	getAgentModels: (daemonId: string, agent: string) => call<ModelsResponse>(daemonId, "GET", `/api/v1/agents/${encodeURIComponent(agent)}/models`),
	getSessionModels: (id: string) => onSession<ModelsResponse>(id, "GET", "/conversation/models"),
	/** The slash commands a new chat with `agent` in the project will likely be offered. */
	getAgentSkills: (agent: string, projectId: string) => {
		const { daemonId, id } = target(projectId);
		return call<ConversationSkillsResponse>(daemonId, "GET", `/api/v1/agents/${encodeURIComponent(agent)}/skills?projectId=${encodeURIComponent(id)}`);
	},
	getSessionSkills: (id: string) => onSession<ConversationSkillsResponse>(id, "GET", "/conversation/skills"),
	setSessionSettings: (id: string, settings: TurnSettings) => onSession<TurnSettings>(id, "PATCH", "/conversation/settings", settings),
	/** Marks the chat done (`true`) or reopens it. */
	setDone: async (id: string, done: boolean) =>
		map(await onSession<{ session: SessionView }>(id, done ? "POST" : "DELETE", "/done"), (d) => ({ session: qualifySession(target(id).daemonId, d.session) })),
	/** Marks the chat done (`true`): the daemon ends it and cleans up its worktree 12 hours later. `false` takes that back. */
	setFinished: async (id: string, finished: boolean) =>
		map(await onSession<{ session: SessionView }>(id, finished ? "POST" : "DELETE", "/finish"), (d) => ({ session: qualifySession(target(id).daemonId, d.session) })),
	endSession: (id: string) => onSession<{ ok: boolean; sessionId: string }>(id, "DELETE", ""),
	getConversation: async (id: string) => map(await onSession<ConversationSnapshot>(id, "GET", "/conversation"), (d) => ({ ...d, sessionId: id })),
	/** One file's edits; `turnId` limits them to that turn. */
	getFileDiff: (id: string, path: string, turnId?: string) =>
		onSession<FileDiffResponse>(id, "GET", `/conversation/file-diff?path=${encodeURIComponent(path)}${turnId ? `&turnId=${encodeURIComponent(turnId)}` : ""}`),
	/** The chat's attached pull requests as last read; `refresh` asks their hosts first and attaches those from the chat's branch. */
	getPullRequests: (id: string, refresh = false) => onSession<SessionPullRequests>(id, "GET", refresh ? "/pr?refresh=true" : "/pr"),
	/** Attaches a pull request by its link or its number (`#12`). */
	attachPullRequest: (id: string, pr: string) => onSession<SessionPullRequests>(id, "POST", "/pr", { pr }),
	detachPullRequest: (id: string, url: string) => onSession<SessionPullRequests>(id, "DELETE", `/pr?url=${encodeURIComponent(url)}`),
	/** The worktree's uncommitted files and the commits its base branch does not have. */
	getWorkspaceGit: (id: string) => onSession<WorkspaceGit>(id, "GET", "/workspace/git"),
	/** One uncommitted file, before and after. */
	getWorkspaceFile: (id: string, path: string) => onSession<WorkspaceFileChange>(id, "GET", `/workspace/git/file?path=${encodeURIComponent(path)}`),
	/** One commit's message and the files it changed. */
	getWorkspaceCommit: (id: string, sha: string) => onSession<GitCommitDetail>(id, "GET", `/workspace/git/commit?sha=${encodeURIComponent(sha)}`),
	/** One of a commit's files, before and after it. */
	getWorkspaceCommitFile: (id: string, sha: string, path: string) =>
		onSession<WorkspaceFileChange>(id, "GET", `/workspace/git/commit/file?sha=${encodeURIComponent(sha)}&path=${encodeURIComponent(path)}`),
	/** Uploads a file to a daemon, for a message to name by the id it gets. */
	uploadFile: async (daemonId: string, file: File) => {
		const bytes = new Uint8Array(await file.arrayBuffer());
		const res = await call<{ file: MessageFile }>(daemonId, "POST", `/api/v1/attachments?name=${encodeURIComponent(file.name)}`, bytes);
		// A server's daemon can be older than this app.
		if (!res.ok && res.status === 404) return { ...res, error: { ...res.error, message: "This server's orc is too old to take files. Update it first." } };
		return res;
	},
	sendMessage: async (id: string, text: string, clientMessageId: string, attached: Attached = {}) =>
		onSession<{ duplicate: boolean; turnId: string; state: string }>(id, "POST", "/conversation/messages", { text, clientMessageId, ...attached, ...(await sender()) }),
	/** One image a message carries (`index` from 0). */
	getMessageImage: (id: string, messageId: string, index: number) =>
		onSession<ImageContent>(id, "GET", `/conversation/messages/${encodeURIComponent(messageId)}/images/${index}`),
	/** Every bot on a daemon. One from before bots answers 404. */
	listBots: async (daemonId: string) => map(await call<{ bots: Bot[] }>(daemonId, "GET", "/api/v1/bots"), (d) => ({ bots: (d.bots ?? []).map((b) => qualifyBot(daemonId, b)) })),
	/** Makes a bot on `daemonId`'s computer, where it lives. Talk to it with the calls for chats. */
	createBot: async (daemonId: string, fields: BotFields) => map(await call<{ bot: Bot }>(daemonId, "POST", "/api/v1/bots", fields), (d) => ({ bot: qualifyBot(daemonId, d.bot) })),
	/** `readSequence`: the last item of its conversation the user has seen. */
	updateBot: async (qualified: string, changes: Partial<BotFields> & { pinned?: boolean; readSequence?: number }) => {
		const { daemonId, id } = target(qualified);
		return map(await call<{ bot: Bot }>(daemonId, "PATCH", botPath(id), changes), (d) => ({ bot: qualifyBot(daemonId, d.bot) }));
	},
	/** Ends the bot and its tasks, and removes its files. */
	deleteBot: (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return call<unknown>(daemonId, "DELETE", botPath(id));
	},
	/** The bot's tasks, newest first. */
	listBotTasks: async (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return map(await call<{ tasks: BotTask[] }>(daemonId, "GET", `${botPath(id)}/tasks`), (d) => ({ tasks: (d.tasks ?? []).map((t) => qualifyTask(daemonId, t)) }));
	},
	stopBotTask: (bot: string, task: string) => {
		const { daemonId, id } = target(bot);
		return call<unknown>(daemonId, "POST", `${botPath(id)}/tasks/${encodeURIComponent(target(task).id)}/stop`);
	},
	/** Every plugin there is, and what this bot has of each. */
	listBotPlugins: (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return call<{ plugins: BotPlugin[] }>(daemonId, "GET", `${botPath(id)}/plugins`);
	},
	/** Gives the bot a plugin, or changes the settings of one it has. */
	putBotPlugin: (qualified: string, plugin: string, settings: Record<string, string>) => {
		const { daemonId, id } = target(qualified);
		return call<unknown>(daemonId, "PUT", `${botPath(id)}/plugins/${plugin}`, { settings });
	},
	deleteBotPlugin: (qualified: string, plugin: string) => {
		const { daemonId, id } = target(qualified);
		return call<unknown>(daemonId, "DELETE", `${botPath(id)}/plugins/${plugin}`);
	},
	/** What the bot and its tasks may do without asking. */
	listBotGrants: (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return call<{ grants: BotGrant[] }>(daemonId, "GET", `${botPath(id)}/grants`);
	},
	revokeBotGrant: (qualified: string, tool: string) => {
		const { daemonId, id } = target(qualified);
		return call<unknown>(daemonId, "DELETE", `${botPath(id)}/grants/${encodeURIComponent(tool)}`);
	},
	/** What the bot remembers, oldest first. */
	listBotMemories: (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return call<{ memories: BotMemory[] }>(daemonId, "GET", `${botPath(id)}/memories`);
	},
	addBotMemory: (qualified: string, text: string) => {
		const { daemonId, id } = target(qualified);
		return call<{ memory: BotMemory }>(daemonId, "POST", `${botPath(id)}/memories`, { text });
	},
	updateBotMemory: (qualified: string, memory: number, text: string) => {
		const { daemonId, id } = target(qualified);
		return call<{ memory: BotMemory }>(daemonId, "PATCH", `${botPath(id)}/memories/${memory}`, { text });
	},
	deleteBotMemory: (qualified: string, memory: number) => {
		const { daemonId, id } = target(qualified);
		return call<unknown>(daemonId, "DELETE", `${botPath(id)}/memories/${memory}`);
	},
	interrupt: (id: string) => onSession<unknown>(id, "POST", "/conversation/interrupt"),
	listSchedules: async (daemonId: string) =>
		map(await call<{ schedules: Schedule[] }>(daemonId, "GET", "/api/v1/schedules"), (d) => ({ schedules: (d.schedules ?? []).map((s) => qualifySchedule(daemonId, s)) })),
	/** A schedule in the project, on its daemon; with `sessionId` (a chat in that project) it sends to that chat. */
	createSchedule: async (projectId: string, fields: ScheduleFields, sessionId?: string) => {
		const { daemonId, id } = target(projectId);
		const session = sessionId ? target(sessionId).id : undefined;
		return map(await call<{ schedule: Schedule }>(daemonId, "POST", "/api/v1/schedules", { ...fields, projectId: id, sessionId: session }), (d) => ({
			schedule: qualifySchedule(daemonId, d.schedule),
		}));
	},
	/** A schedule of plain chats on `daemonId`'s computer: it starts a plain chat each time, or with `sessionId` (a plain chat there) sends to it. */
	createPlainSchedule: async (daemonId: string, fields: ScheduleFields, sessionId?: string) => {
		const session = sessionId ? target(sessionId).id : undefined;
		const { harness: _harness, permissionMode: _mode, ...plain } = fields;
		return map(await call<{ schedule: Schedule }>(daemonId, "POST", "/api/v1/schedules", { ...plain, kind: "chat", sessionId: session }), (d) => ({
			schedule: qualifySchedule(daemonId, d.schedule),
		}));
	},
	/** A routine of the bot's: a background task on a timetable. */
	createRoutine: async (bot: string, fields: ScheduleFields) => {
		const { daemonId, id } = target(bot);
		const { harness: _harness, permissionMode: _mode, ...routine } = fields;
		return map(await call<{ schedule: Schedule }>(daemonId, "POST", "/api/v1/schedules", { ...routine, kind: "bot", sessionId: id }), (d) => ({
			schedule: qualifySchedule(daemonId, d.schedule),
		}));
	},
	updateSchedule: async (qualified: string, changes: Partial<ScheduleFields> & { enabled?: boolean }) => {
		const { daemonId, id } = target(qualified);
		return map(await call<{ schedule: Schedule }>(daemonId, "PATCH", schedulePath(id), changes), (d) => ({ schedule: qualifySchedule(daemonId, d.schedule) }));
	},
	deleteSchedule: (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return call<null>(daemonId, "DELETE", schedulePath(id));
	},
	/** Fires the schedule now; when it runs next does not change. */
	runSchedule: async (qualified: string) => {
		const { daemonId, id } = target(qualified);
		return map(await call<{ run: ScheduleRun }>(daemonId, "POST", `${schedulePath(id)}/run`), (d) => ({ run: qualifyRun(daemonId, d.run) }));
	},
	/** The schedule's latest runs, newest first. */
	listScheduleRuns: async (qualified: string, limit = 20) => {
		const { daemonId, id } = target(qualified);
		return map(await call<{ runs: ScheduleRun[] }>(daemonId, "GET", `${schedulePath(id)}/runs?limit=${limit}`), (d) => ({ runs: (d.runs ?? []).map((r) => qualifyRun(daemonId, r)) }));
	},
	/** `answers` goes with the decision on a question request (the approval's `detail.questions`). */
	resolveApproval: (id: string, requestId: string, decisionId: string, answers?: QuestionAnswers) =>
		onSession<unknown>(id, "POST", `/conversation/approvals/${encodeURIComponent(requestId)}/resolve`, answers ? { decisionId, answers } : { decisionId }),
};

/** `GET /api/v1/daemon`. */
export interface DaemonDetails {
	service: string;
	version: string;
	pid: number;
	startedAt: string;
	home: string;
	dataDir: string;
	/** What it can do that an older daemon ignores without saying so; absent on those. */
	features?: string[];
}

/** The error's message plus the daemon's suggested fix, when it gave one. */
export function describeError(error: ApiErrorBody): { message: string; fix?: string } {
	const fix = typeof error.details?.suggestedFix === "string" ? error.details.suggestedFix : undefined;
	return { message: error.message, fix };
}
