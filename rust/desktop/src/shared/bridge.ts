import type { ChatWindowTarget } from "./chat-window";
import type { ChatToOpen, NotificationSettings } from "./notifications";
import type { OpenInResult, OpenTargets } from "./open-in";
import type { CursorPoint, DesktopWindowState, WindowBounds, WindowControl } from "./window-chrome";
import type { WindowTheme } from "./window-theme";
import type { CloseAction, CloseSettings } from "./window-close";

// The contract between the main process and the renderer.
//
// The renderer never talks to the daemon directly: it has no token and its
// requests would carry an Origin, which the daemon refuses. It asks the main
// process through `window.orc`, and the main process calls the daemon.

/** Set on a daemon on another machine (a server), not this computer's own. */
export interface RemoteServer {
	/** `http(s)://host:port[/prefix]`. */
	url: string;
}

export type DaemonState =
	| { phase: "starting"; remote?: RemoteServer }
	| {
			phase: "ready";
			pid: number;
			port: number;
			version: string;
			home: string;
			/** Where it is reached: `127.0.0.1:port`, or the server's `host:port`. */
			address: string;
			remote?: RemoteServer;
			/** The server runs another major or minor version than this app. */
			versionMismatch?: { app: string; daemon: string };
	  }
	| {
			phase: "failed";
			message: string;
			detail?: string;
			remote?: RemoteServer;
			/** Remote only: the server is not answering (retried by itself), or refused the token. */
			reason?: "unreachable" | "unauthorized";
	  };

/** One daemon the app is connected to. */
export interface DaemonInfo {
	/** `local` (this computer's own), `env` (ORC_REMOTE_URL) or a saved server's id. */
	id: string;
	/** "This computer", or the server's `host:port`. */
	label: string;
	state: DaemonState;
}

/** The daemons the app connects to, as Settings shows them. Tokens are never sent to the renderer. */
export interface ConnectionsView {
	/** Whether this computer's own daemon runs. */
	local: boolean;
	/** The saved servers, also those switched off. */
	servers: { id: string; url: string; name?: string; hasToken: boolean; enabled: boolean }[];
	/** Set when `ORC_REMOTE_URL` chose the one daemon for this run; Settings cannot change anything then. */
	fromEnv?: { url: string };
}

/**
 * A change Settings makes. A saved server is connected to only once it
 * answers with the token; `token` omitted keeps the saved one. `name` is what
 * the app calls the server (empty: its address); changing only the name of a
 * saved server does not reconnect to it.
 */
export type ConnectionChange =
	| { kind: "local"; enabled: boolean }
	| { kind: "save-server"; id?: string; url: string; token?: string; name?: string }
	| { kind: "server-enabled"; id: string; enabled: boolean }
	| { kind: "remove-server"; id: string };

export type ConnectionResult = { ok: true; version?: string } | { ok: false; message: string; detail?: string };

/** A clone to prepare (`CloneProjectInput`). Without `destinationParent` it goes to the daemon's `<ORC_HOME>/repos`. */
export interface CloneInput {
	remoteUrl: string;
	destinationParent?: string;
	name?: string;
}

/** `CloneProgress`: the git step a clone is on. */
export interface CloneProgress {
	phase: string;
	attempt: number;
	percent?: number | null;
}

/** `ClonePreparationResult`: a checkout waiting to be registered with its `preparationId`. */
export interface ClonePreparation {
	path: string;
	remoteUrl: string;
	preparationId: string;
}

/** One frame of a clone's stream (`ClonePrepareStreamEvent`). */
export type CloneEvent = { progress: CloneProgress } | { result: ClonePreparation } | { error: ApiErrorBody };

/** `FSEntry` / `ListDirsResponse` from `GET /api/v1/fs/dirs`. */
export interface FsEntry {
	name: string;
	path: string;
	gitRepo: boolean;
}

export interface DirListing {
	path: string;
	parent: string;
	entries: FsEntry[];
	truncated?: boolean;
}

/**
 * The app updater (src/main/updater.ts). `current` is the running version.
 * `unsupported`: a development run, or a build that does not know its
 * release repository. `idle`: no update; `checkedAt` is the last check that
 * found none.
 */
export type UpdatePhase =
	| { phase: "unsupported" }
	| { phase: "idle"; checkedAt?: string }
	| { phase: "checking" }
	| { phase: "downloading"; version: string; percent: number }
	| { phase: "ready"; version: string }
	| { phase: "error"; message: string };

export type UpdateState = { current: string } & UpdatePhase;

export type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export interface DaemonRequest {
	method: HttpMethod;
	/** Must start with `/api/v1/`. */
	path: string;
	/** Sent as JSON; a `Uint8Array` (a file to upload) as its bytes. */
	body?: unknown;
}

export interface DaemonResponse<T = unknown> {
	status: number;
	ok: boolean;
	/** Parsed JSON body; `null` when the response had none. */
	body: T | null;
}

/** Error body in the Go daemon's envelope shape. */
export interface ApiErrorBody {
	error: string;
	code: string;
	message: string;
	requestId?: string;
	details?: Record<string, unknown>;
}

/** One change from `GET /api/v1/events` (the Go daemon's `cdc.Event`). */
export interface ChangeEvent {
	/** Desktop-only: the daemon it came from (added by the main process). */
	daemonId: string;
	seq: number;
	projectId: string;
	sessionId?: string;
	type: string;
	payload: unknown;
	createdAt: string;
}

/** `ProjectSummary` from `GET /api/v1/projects`. */
export interface ProjectSummary {
	id: string;
	name: string;
	path: string;
	kind: string;
	sessionPrefix: string;
	folderMissing: boolean;
}

/** `Project` from `GET /api/v1/projects/{id}` and `POST /api/v1/projects`. */
export interface Project {
	id: string;
	name: string;
	kind: string;
	path: string;
	repo: string;
	defaultBranch: string;
	folderMissing: boolean;
	agent: string;
}


/** `ControllersSessionView`, the fields the slim app reads. */
export interface SessionView {
	id: string;
	projectId: string;
	displayName: string;
	mode: string;
	harness: string;
	/** `working`, `needs_input`, `done`, `idle`, `exited` or `terminated`. */
	status: string;
	displayStatus: string;
	activity: { state: string; lastActivityAt: string };
	isTerminated: boolean;
	provisionState?: "provisioning" | "ready" | "failed";
	provisionError?: string;
	lastTurnError?: string;
	/** Set while the agent is stopped but the conversation can be resumed (after a restart). */
	hibernatedAt?: string;
	/** Rust-only. Set while the chat is archived (the API calls it done); a message brings it back. */
	doneAt?: string;
	/** Rust-only. Set once the chat is marked done: when the daemon ends it and cleans up its worktree. A message calls it off. */
	endsAt?: string;
	/** `orchestrator/<session id>`, once the worktree's branch exists. */
	branch?: string;
	workspacePath?: string;
	/**
	 * Rust-only. `state` is `preparing`, `ready`, `removed` or `kept`.
	 * `note` explains a preparing worktree, uncommitted changes, or a kept branch.
	 */
	workspace?: {
		kind: string;
		path?: string;
		base?: { ref: string; sha: string };
		state: string;
		note?: string;
		/** On a bot's background task: the bot's id. */
		botId?: string;
	};
	createdAt: string;
	updatedAt: string;
}

export interface ConversationTurn {
	id: string;
	/** `queued`, `running`, `completed`, `interrupted`, `failed` or `cancelled`. */
	state: string;
	requestedAt: string;
	startedAt?: string;
	completedAt?: string;
	errorMessage?: string;
	failureCode?: string;
	anchorSequence: number;
	/** What the turn's edit tools changed so far; absent when it made no edit. */
	diff?: TurnDiff;
}

/** A turn's changed files (`ConversationTurnDiff`). */
export interface TurnDiff {
	files: DiffFile[];
	truncated?: boolean;
}

export interface DiffFile {
	/** As the agent reported it: usually absolute. */
	path: string;
	/** `added`, `modified`, `deleted` or `renamed`. */
	status: string;
	additions: number;
	deletions: number;
}

/** One edit of a file (`GET .../conversation/file-diff`). */
export interface FileEdit {
	activityId: string;
	turnId?: string;
	at: string;
	/** `added`, `modified` or `deleted`. */
	status: string;
	/** The text the edit replaced: absent for a file it created, or when omitted. */
	oldText?: string;
	/** The text after the edit: absent when omitted. Often a snippet, not the whole file. */
	newText?: string;
	/** The edit happened but its text was not kept. */
	omitted?: boolean;
}

/** A file's edits in order, for the whole chat or one turn. */
export interface FileDiffResponse {
	path: string;
	turnId?: string;
	edits: FileEdit[];
}

/** A file git lists as uncommitted. */
export interface GitFile {
	/** Relative to the worktree. */
	path: string;
	oldPath?: string;
	/** `added`, `modified`, `deleted`, `renamed`, `untracked` or `conflicted`. */
	status: string;
	/** Absent for a binary or very large file. */
	additions?: number;
	deletions?: number;
}

export interface GitCommit {
	sha: string;
	subject: string;
	author: string;
	at: string;
	additions: number;
	deletions: number;
}

/** `GET /api/v1/sessions/{id}/workspace/git`. */
export interface WorkspaceGit {
	branch?: string;
	/** What the commits are compared with; absent when nothing is known. */
	base?: { ref: string; sha: string };
	files: GitFile[];
	filesTotal: number;
	/** Those the base does not have, newest first. */
	commits: GitCommit[];
	commitsTotal: number;
}

/** `GET /api/v1/sessions/{id}/workspace/git/commit`: a commit against its first parent. */
export interface GitCommitDetail extends GitCommit {
	/** The message after the subject; may be empty. */
	body: string;
	merge: boolean;
	files: GitFile[];
	filesTotal: number;
}

/** A file at `HEAD` and now (`.../workspace/git/file`), or before and after a commit (`.../git/commit/file`). */
export interface WorkspaceFileChange {
	path: string;
	/** Absent when the file did not change. */
	status?: string;
	oldText?: string;
	newText?: string;
	/** Binary or too large. */
	omitted?: boolean;
}

/** A pull request (GitLab: merge request) attached to a chat, as its code host last described it. */
export interface PullRequest {
	/** Its page; names it within the chat. */
	url: string;
	/** `github` for now. */
	provider: string;
	host: string;
	/** `owner/name`. */
	repo: string;
	number: number;
	title: string;
	state: "open" | "draft" | "merged" | "closed";
	author: string;
	sourceBranch: string;
	targetBranch: string;
	additions: number;
	deletions: number;
	ci: {
		state: "unknown" | "pending" | "passing" | "failing";
		/** `status`: `queued`, `in_progress`, `passed`, `failed`, `skipped`, `cancelled` or `unknown`. */
		checks: { name: string; status: string; url?: string }[];
	};
	review: { decision: "none" | "approved" | "changes_requested" | "review_required" };
	mergeability: { state: "unknown" | "mergeable" | "conflicting" | "blocked" | "unstable" };
	updatedAt: string;
	/** `branch` when orc found it by the chat's branch, `manual` when the user attached it. */
	source: string;
	observedAt: string;
}

/** `GET /api/v1/sessions/{id}/pr`. */
export interface SessionPullRequests {
	prs: PullRequest[];
	/** Why a code host could not be asked; `prs` is then what was known before. */
	problem?: { code: string; message: string };
}

export interface ConversationMessage {
	kind: "message";
	id: string;
	sequence: number;
	revision: number;
	role: "user" | "assistant";
	origin: string;
	text: string;
	streaming: boolean;
	createdAt: string;
	turnId?: string;
	clientMessageId?: string;
	/** The images a user's message carries, in order; absent without one. */
	content?: { type: "image"; mimeType: string }[];
	/** The files it carries, in order; absent without one. */
	files?: MessageFile[];
}

/** A file a message carries. */
export interface MessageFile {
	id: string;
	name: string;
	size: number;
}

/** An image as the daemon sends and takes it: base64 data. */
export interface ImageContent {
	mimeType: string;
	data: string;
}

export interface ApprovalOption {
	id: string;
	name: string;
	/** `allow_once`, `allow_always`, `reject_once` or `reject_always`. */
	kind: string;
}

/** One question the agent asks, with the answers it offers (Claude Code's AskUserQuestion). */
export interface AgentQuestion {
	question: string;
	/** A short label for it (up to 12 characters). */
	header?: string;
	multiSelect?: boolean;
	options: { label: string; description?: string }[];
}

/** Question text → the chosen label or the user's own words; a list of them for a multi-select question. */
export type QuestionAnswers = Record<string, string | string[]>;

export interface ConversationActivity {
	kind: "activity";
	id: string;
	sequence: number;
	revision: number;
	/** `command`, `file_change`, `reasoning`, `plan`, `approval`, `mcp_tool`, ... */
	activityKind: string;
	/** `running`, `completed`, `failed`, `cancelled`, `pending` or `resolved`. */
	status: string;
	summary: string;
	createdAt: string;
	turnId?: string;
	requestId?: string;
	detail?: {
		text?: string;
		options?: ApprovalOption[];
		decision?: string;
		/** Rust-only: on a bot's approval, the whole text it would send. */
		preview?: string;
		/** Rust-only: set on an approval where the agent asks the user to choose answers (Claude Code's AskUserQuestion). */
		questions?: AgentQuestion[];
		/** Rust-only: the answers sent with the decision, question text → answer(s). */
		answers?: QuestionAnswers;
		entries?: { content: string; status: string; priority: string }[];
		locations?: string[];
		[key: string]: unknown;
	};
}

/** `ConversationSnapshotResponse`, the fields the slim app reads. */
export interface ConversationSnapshot {
	conversationId: string;
	sessionId: string;
	/**
	 * `connecting`, `ready`, `busy`, `hibernated` (no agent running; a message
	 * resumes the conversation) or `stopped` (no agent; a message starts one).
	 */
	controller: string;
	title: string;
	latestSequence: number;
	turns: ConversationTurn[];
	messages: ConversationMessage[];
	activities: ConversationActivity[];
	/** The model and permission mode the chat runs with. */
	settings?: TurnSettings;
	/** How full the context window is; null until the agent reports it. */
	usage?: ConversationUsage | null;
}

/** `ConversationTurnSettingsPayload` (the parts this port uses). */
export interface TurnSettings {
	/** The agent's model id (`opus`, ...); absent for its default. */
	model?: string;
	/** `default`, `accept-edits`, `auto` or `bypass-permissions`. */
	approvalMode?: string;
	planMode?: boolean;
}

export interface ConversationUsage {
	contextUsed: number;
	contextWindow: number;
}

export interface ChatModel {
	id: string;
	displayName: string;
	description?: string;
	default: boolean;
}

/** One permission mode the agent offers, in the Go API's terms. */
export interface PermissionModeChoice {
	approvalMode: string;
	planMode: boolean;
	/** The agent's own name for it ("Manual", "Accept Edits", ...). */
	name: string;
	description?: string;
}

/**
 * A slash command the agent accepts (`ConversationSkillResponse`): a built-in,
 * or a skill or custom command it reports the same way. Run by sending
 * `/name args` as an ordinary message.
 */
export interface ConversationSkill {
	name: string;
	displayName: string;
	description?: string;
	/** What to type after the name (`<instructions>`), when it takes input. */
	inputHint?: string;
	/** Always `agent` here: ACP does not say which kind a command is. */
	source?: string;
}

/** `GET .../conversation/skills` and `GET /api/v1/agents/{agent}/skills`. */
export interface ConversationSkillsResponse {
	skills: ConversationSkill[];
	/**
	 * Rust-only: the list was reported in another project's chat (none in
	 * this one has yet), so its project skills may not exist here.
	 */
	fromOtherProject?: boolean;
}

/** `GET .../conversation/models` and `GET /api/v1/agents/{agent}/models`. */
export interface ModelsResponse {
	models: ChatModel[];
	selected: TurnSettings;
	permissionModes: PermissionModeChoice[];
}

/** One rolling usage limit (`AgentAccountLimitWindow`). */
export interface AgentAccountLimitWindow {
	/** `five_hour`, `seven_day`, `seven_day_opus`, `seven_day_sonnet` or `model:<name>`. */
	id: string;
	label: string;
	/** 0–100. */
	usedPercent: number;
	resetsAt?: string | null;
	durationMinutes?: number;
}

/** `AgentAccountLimits`. */
export interface AgentAccountLimits {
	windows: AgentAccountLimitWindow[];
	fetchedAt: string;
	extraUsage?: { enabled: boolean; usedCredits?: number | null; monthlyLimit?: number | null; currency?: string };
}

/** One account of `GET /api/v1/agents/accounts`; the Rust daemon reports only `device-claude`. */
export interface AgentAccount {
	id: string;
	provider: "claude" | "codex" | "agy";
	device: boolean;
	kind: string;
	default: boolean;
	signedIn: boolean;
	loggedIn: boolean;
	plan?: string;
	limits?: AgentAccountLimits;
	/** Why the limits are missing or old. */
	problem?: string;
	problemKind?: "slow" | "rate_limited" | "unavailable" | "cli_missing" | "other_login" | "other_org";
}

export interface OrcBridge {
	/** Every daemon the app is connected to, this computer's first. */
	getDaemons(): Promise<DaemonInfo[]>;
	/** Called with the whole list whenever a daemon is added, removed or changes state. Returns an unsubscribe function. */
	onDaemons(listener: (daemons: DaemonInfo[]) => void): () => void;
	restartDaemon(daemonId: string): Promise<void>;
	/** Which daemons the app connects to (Settings → Servers). */
	getConnections(): Promise<ConnectionsView>;
	/** Changes them; a server is connected to only once it answers with the token. */
	updateConnections(change: ConnectionChange): Promise<ConnectionResult>;
	request<T = unknown>(daemonId: string, req: DaemonRequest): Promise<DaemonResponse<T>>;
	/** Live changes from every daemon, each with its `daemonId`. Returns an unsubscribe function. */
	onDaemonEvent(listener: (event: ChangeEvent) => void): () => void;
	/** Starts preparing a clone on a daemon; its frames arrive through `onCloneEvent` with the returned id. */
	startClone(daemonId: string, input: CloneInput): Promise<string>;
	/** Cancels a running clone: the daemon ends git and removes its staging folder. */
	cancelClone(cloneId: string): Promise<void>;
	/** Each frame of every clone this window started. Returns an unsubscribe function. */
	onCloneEvent(listener: (cloneId: string, event: CloneEvent) => void): () => void;
	/** The native folder picker, for this computer's daemon; `null` when cancelled. */
	pickFolder(): Promise<string | null>;
	/** Opens a folder of `daemonId`'s in the system file manager; only this computer's daemon's folders can be opened. */
	openPath(daemonId: string, path: string): Promise<{ ok: boolean; message?: string }>;
	/** Puts text on the system clipboard; false when it could not. */
	copyText(text: string): Promise<boolean>;
	/** The editors, file manager and terminals a worktree can open in. */
	getOpenTargets(): Promise<OpenTargets>;
	/** Opens a chat's worktree in `targetId`, or in the app used last. `sessionId` is qualified (`<daemonId>:<id>`, shared/daemon-ids.ts). */
	openSessionIn(sessionId: string, targetId?: string): Promise<OpenInResult>;
	/** Makes an app the "Open in" button's default without opening anything. */
	setOpenInDefault(targetId: string): Promise<{ ok: true } | { ok: false; message: string }>;
	/** Picks the terminal Neovim and other terminal editors open in. */
	setOpenInTerminal(terminalId: string): Promise<{ ok: true } | { ok: false; message: string }>;
	/** `process.platform`, or the browser's platform string in the preview. */
	platform: string;
	/** The computer's regional format (`sv-SE`), which can differ from its language. */
	getSystemLocale(): Promise<string>;
	getWindowState(): Promise<DesktopWindowState>;
	/** Returns an unsubscribe function. */
	onWindowState(listener: (state: DesktopWindowState) => void): () => void;
	/** Minimize, toggle maximize, or close the desktop window. */
	windowControl(action: WindowControl): Promise<boolean>;
	getWindowBounds(): Promise<WindowBounds>;
	/** Moves or resizes the window. False when the bounds were rejected. */
	setWindowBounds(bounds: WindowBounds): Promise<boolean>;
	/** Where the pointer is in the page's coordinates, even outside the page or over a drag region. Null without a window. */
	getCursorPoint(): Promise<CursorPoint | null>;
	/** Opens a chat in a window of its own, or brings its window forward. False when refused. */
	openChatWindow(target: ChatWindowTarget): Promise<boolean>;
	/** The ids of the chats open in windows of their own. */
	getChatWindows(): Promise<string[]>;
	/** Called with the new ids whenever a chat window opens or closes. Returns an unsubscribe function. */
	onChatWindows(listener: (sessionIds: string[]) => void): () => void;
	/** What the app notifies about while it is not focused (Settings → Notifications). */
	getNotificationSettings(): Promise<NotificationSettings>;
	/** Changes the given choices and leaves the others; resolves to all of them. */
	updateNotificationSettings(change: Partial<NotificationSettings>): Promise<NotificationSettings>;
	/** Tells which chat (qualified id) this window shows, so its notification goes once the user sees it. */
	setShownChat(sessionId: string | null): Promise<void>;
	/** The chat a clicked notification asks the main window to show, once; null when there is none. */
	takeChatToOpen(): Promise<ChatToOpen | null>;
	/** Called when there is a chat to take. Returns an unsubscribe function. */
	onChatToOpen(listener: () => void): () => void;
	getUpdateState(): Promise<UpdateState>;
	/** Returns an unsubscribe function. */
	onUpdateState(listener: (state: UpdateState) => void): () => void;
	/** Looks for a newer release now; a found one downloads in the background. */
	checkForUpdates(): Promise<void>;
	/** Quits, installs the downloaded update and starts the new version. False when none is ready. */
	installUpdate(): Promise<boolean>;
	/** Matches the native window (background, system color scheme) to the app's theme. */
	setWindowTheme(theme: WindowTheme): Promise<void>;
	/** What closing the main window does. */
	getCloseSettings(): Promise<CloseSettings>;
	/** Saves the choice; false when it could not be saved. */
	setCloseAction(action: CloseAction): Promise<boolean>;
	/** Called when the tray's "New chat" is waiting for {@link takeNewChat}. Returns an unsubscribe function. */
	onNewChat(listener: () => void): () => void;
	/** Whether the tray asked for a new chat; true once per ask. A window just opened for it asks when ready. */
	takeNewChat(): Promise<boolean>;
}

export const IPC = {
	daemonsGet: "orc:daemons:get",
	daemonsChanged: "orc:daemons:changed",
	restart: "orc:daemon:restart",
	connectionsGet: "orc:connections:get",
	connectionsUpdate: "orc:connections:update",
	request: "orc:daemon:request",
	event: "orc:daemon:event",
	pickFolder: "orc:dialog:pick-folder",
	cloneStart: "orc:clone:start",
	cloneCancel: "orc:clone:cancel",
	cloneEvent: "orc:clone:event",
	openPath: "orc:shell:open-path",
	copyText: "orc:clipboard:write-text",
	openTargets: "orc:open-in:targets",
	openSessionIn: "orc:open-in:open",
	openInTerminal: "orc:open-in:terminal",
	openInDefault: "orc:open-in:default",
	windowGetState: "orc:window:get-state",
	windowState: "orc:window:state",
	windowControl: "orc:window:control",
	windowGetBounds: "orc:window:get-bounds",
	windowSetBounds: "orc:window:set-bounds",
	windowCursorPoint: "orc:window:cursor-point",
	windowOpenChat: "orc:window:open-chat",
	windowGetChatWindows: "orc:window:get-chat-windows",
	windowChatWindows: "orc:window:chat-windows",
	notificationsGet: "orc:notifications:get",
	notificationsUpdate: "orc:notifications:update",
	shownChat: "orc:notifications:shown-chat",
	chatToOpen: "orc:notifications:chat-to-open",
	systemLocale: "orc:system-locale",
	takeChatToOpen: "orc:notifications:take-chat-to-open",
	updateGetState: "orc:update:get-state",
	updateState: "orc:update:state",
	updateCheck: "orc:update:check",
	updateInstall: "orc:update:install",
	themeSet: "orc:theme:set",
	closeGet: "orc:close:get",
	closeSet: "orc:close:set",
	newChat: "orc:tray:new-chat",
	newChatTake: "orc:tray:take-new-chat",
} as const;
