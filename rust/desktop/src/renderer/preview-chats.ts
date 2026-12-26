// Development only: an in-memory stand-in for the daemon's chat endpoints, so
// the chat UI can be looked at in a plain browser. One seeded chat shows every
// timeline item; new messages stream a short reply.

import type {
	ConversationActivity,
	ConversationMessage,
	ConversationSnapshot,
	ConversationTurn,
	MessageFile,
	DaemonRequest,
	DaemonResponse,
	FileDiffResponse,
	FileEdit,
	GitCommitDetail,
	ModelsResponse,
	PullRequest,
	SessionView,
	TurnSettings,
	WorkspaceGit,
} from "../shared/bridge";

/** What Claude Code offers, roughly (the real list comes from the agent). */
const CATALOG: Omit<ModelsResponse, "selected"> = {
	models: [
		{ id: "default", displayName: "Default (recommended)", description: "Opus 5.5 · Best for everyday, complex tasks", default: true },
		{ id: "opus", displayName: "Opus 5.5", default: false },
		{ id: "sonnet", displayName: "Sonnet 5.5", default: false },
		{ id: "fable", displayName: "Fable 5.2", default: false },
		{ id: "haiku", displayName: "Haiku 5.5", default: false },
	],
	permissionModes: [
		{ approvalMode: "auto", planMode: false, name: "Auto", description: "Approves routine actions and asks about risky ones" },
		{ approvalMode: "default", planMode: false, name: "Manual", description: "Asks before edits and commands" },
		{ approvalMode: "accept-edits", planMode: false, name: "Accept Edits", description: "File edits apply without asking" },
		{ approvalMode: "default", planMode: true, name: "Plan Mode", description: "Plans without making changes" },
		{ approvalMode: "bypass-permissions", planMode: false, name: "Bypass Permissions", description: "Never asks before acting" },
	],
};
const WINDOW = 200_000;

export type Chat = { view: SessionView; conv: ConversationSnapshot; timers: ReturnType<typeof setTimeout>[] };
type Emit = (type: string, projectId: string, sessionId: string) => void;

const now = () => new Date().toISOString();

function view(id: string, projectId: string, displayName: string, status = "idle"): SessionView {
	const labels: Record<string, string> = { idle: "Idle", working: "Working", needs_input: "Needs input", done: "Archived", terminated: "Terminated" };
	return {
		id,
		projectId,
		displayName,
		mode: "chat",
		harness: "claude-code",
		status,
		displayStatus: labels[status] ?? status,
		activity: { state: status === "working" ? "active" : status === "needs_input" ? "waiting_input" : "idle", lastActivityAt: now() },
		isTerminated: status === "terminated",
		provisionState: "ready",
		// No project: a plain chat, in a folder of its own, with no branch.
		...(projectId
			? {
					branch: `orchestrator/${id}`,
					workspace: {
						kind: "worktree",
						path: `/home/me/.orc/dev/data/worktrees/${projectId}/${id}`,
						base: { ref: "refs/heads/main", sha: "0123abcd" },
						state: "ready",
					},
				}
			: { workspace: { kind: "chat", path: `/home/me/.orc/dev/data/chats/${id}`, state: "ready" } }),
		createdAt: now(),
		updatedAt: now(),
	};
}

const REPLY = [
	"Here is what I found in `src/lib.rs`:\n\n",
	"1. The parser returns early on empty input.\n",
	"2. Errors are wrapped with `anyhow::Context`.\n\n",
	"```rust\nfn parse(input: &str) -> Result<Ast> {\n    if input.is_empty() {\n        return Ok(Ast::default());\n    }\n    todo!()\n}\n```\n\n",
	"To run only the parser tests:\n\n",
	'```bash\n# from the repo root\nexport RUST_LOG=debug\ncargo test -p parser -- --nocapture "empty"\ncargo test -p parser --features "fuzz serde" -- --nocapture --test-threads=1 parse_empty_input_returns_default parse_whitespace_only_returns_default\n```\n\n',
	"Or in PowerShell:\n\n",
	'```powershell\n$env:RUST_LOG = "debug"\ncargo test -p parser -- --nocapture "empty"\n```\n\n',
	"I can add a test for the empty case if you like.",
];

export function createPreviewChats(emit: Emit) {
	const chats = new Map<string, Chat>();
	let n = 0;
	const seqOf = (c: ConversationSnapshot) => ++c.latestSequence;

	const seed = () => {
		const id = "agent-orches-1";
		const conv: ConversationSnapshot = {
			conversationId: id,
			sessionId: id,
			controller: "busy",
			title: "Explain the parser",
			latestSequence: 0,
			turns: [],
			messages: [],
			activities: [],
			settings: { model: "sonnet", approvalMode: "accept-edits" },
			usage: { contextUsed: 148_000, contextWindow: WINDOW },
		};
		const turn = (state: string, extra: Partial<ConversationTurn> = {}): ConversationTurn => ({ id: `t${seqOf(conv)}`, state, requestedAt: now(), anchorSequence: conv.latestSequence, ...extra });
		const msg = (turnId: string, role: "user" | "assistant", text: string): ConversationMessage => ({ kind: "message", id: `m${conv.latestSequence + 1}`, sequence: seqOf(conv), revision: 1, role, origin: role === "user" ? "human" : "provider", text, streaming: false, createdAt: now(), turnId });
		const act = (turnId: string, activityKind: string, status: string, summary: string, detail: ConversationActivity["detail"] = {}, requestId?: string): ConversationActivity => ({ kind: "activity", id: `a${conv.latestSequence + 1}`, sequence: seqOf(conv), revision: 1, activityKind, status, summary, createdAt: now(), turnId, detail, requestId });

		const worktree = `/home/me/.orc/dev/data/worktrees/orc/${id}`;
		const t1 = turn("completed", { startedAt: new Date(Date.now() - 95_000).toISOString(), completedAt: new Date(Date.now() - 12_000).toISOString() });
		conv.turns.push(t1);
		conv.messages.push(msg(t1.id, "user", "How does the parser handle empty input?"));
		conv.activities.push(act(t1.id, "reasoning", "completed", "Thinking", { text: "The user wants the empty-input path. Read lib.rs first." }));
		conv.activities.push(act(t1.id, "mcp_tool", "completed", "Read src/lib.rs", { text: "pub fn parse(input: &str) -> Result<Ast> {\n    if input.is_empty() { return Ok(Ast::default()); }\n    ..." }));
		conv.activities.push(act(t1.id, "command", "completed", "rg -n \"is_empty\" src", { text: "src/lib.rs:2:    if input.is_empty() { return Ok(Ast::default()); }" }));
		conv.activities.push(act(t1.id, "file_change", "completed", "Edit src/parser/tokens.rs", { locations: [`${worktree}/src/parser/tokens.rs`], diff: [{ path: `${worktree}/src/parser/tokens.rs`, status: "modified", additions: 18, deletions: 4 }] }));
		conv.activities.push(act(t1.id, "file_change", "completed", "Edit README.md", { locations: [`${worktree}/README.md`], diff: [{ path: `${worktree}/README.md`, status: "modified", additions: 3, deletions: 1 }] }));
		conv.activities.push(act(t1.id, "file_change", "completed", "Write src/parser/empty.rs", { locations: [`${worktree}/src/parser/empty.rs`], diff: [{ path: `${worktree}/src/parser/empty.rs`, status: "added", additions: 42, deletions: 0 }] }));
		conv.activities.push(act(t1.id, "file_change", "completed", "Edit src/lib.rs", { locations: [`${worktree}/src/lib.rs`], diff: [{ path: `${worktree}/src/lib.rs`, status: "modified", additions: 2, deletions: 2 }] }));
		conv.activities.push(act(t1.id, "file_change", "completed", "Delete src/parser/legacy_whitespace_handling_for_old_inputs.rs", { locations: [`${worktree}/src/parser/legacy_whitespace_handling_for_old_inputs.rs`], diff: [{ path: `${worktree}/src/parser/legacy_whitespace_handling_for_old_inputs.rs`, status: "deleted", additions: 0, deletions: 57 }] }));
		conv.activities.push(act(t1.id, "file_change", "completed", "Write tests/parse_empty.rs", { locations: [`${worktree}/tests/parse_empty.rs`], diff: [{ path: `${worktree}/tests/parse_empty.rs`, status: "added", additions: 25, deletions: 0 }] }));
		conv.activities.push(act(t1.id, "file_change", "completed", "Edit Cargo.toml", { locations: [`${worktree}/Cargo.toml`], diff: [{ path: `${worktree}/Cargo.toml`, status: "modified", additions: 1, deletions: 0 }] }));
		conv.activities.push(act(t1.id, "plan", "completed", "Plan", { entries: [
			{ content: "Read the parser", status: "completed", priority: "high" },
			{ content: "Explain the empty case", status: "completed", priority: "medium" },
			{ content: "Offer a test", status: "pending", priority: "low" },
		] }));
		conv.messages.push(msg(t1.id, "assistant", REPLY.join("")));
		// More files than the list shows at first, so "Show all" has something to open.
		t1.diff = {
			files: [
				{ path: `${worktree}/src/parser/tokens.rs`, status: "modified", additions: 18, deletions: 4 },
				{ path: `${worktree}/README.md`, status: "modified", additions: 3, deletions: 1 },
				{ path: `${worktree}/src/parser/empty.rs`, status: "added", additions: 42, deletions: 0 },
				{ path: `${worktree}/src/lib.rs`, status: "modified", additions: 2, deletions: 2 },
				{ path: `${worktree}/src/parser/legacy_whitespace_handling_for_old_inputs.rs`, status: "deleted", additions: 0, deletions: 57 },
				{ path: `${worktree}/tests/parse_empty.rs`, status: "added", additions: 25, deletions: 0 },
				{ path: `${worktree}/Cargo.toml`, status: "modified", additions: 1, deletions: 0 },
			],
		};
		const t2 = turn("interrupted", { completedAt: now() });
		conv.turns.push(t2);
		conv.messages.push(msg(t2.id, "user", "Run the whole test suite"));
		conv.activities.push(act(t2.id, "command", "cancelled", "cargo test --workspace"));
		const t3 = turn("running");
		conv.turns.push(t3);
		conv.messages.push(msg(t3.id, "user", "Yes, add the test."));
		conv.activities.push(act(t3.id, "approval", "pending", "Edit src/lib.rs", { options: [
			{ id: "allow", name: "Allow", kind: "allow_once" },
			{ id: "always", name: "Always allow", kind: "allow_always" },
			{ id: "reject", name: "Reject", kind: "reject_once" },
		] }, "req-1"));
		chats.set(id, { view: view(id, "orc", "Explain the parser", "needs_input"), conv, timers: [] });
	};
	seed();

	const touch = (chat: Chat, status?: string) => {
		if (status) Object.assign(chat.view, view(chat.view.id, chat.view.projectId, chat.view.displayName, status), { createdAt: chat.view.createdAt });
		chat.conv.controller = chat.view.isTerminated ? "stopped" : chat.view.status === "idle" || chat.view.status === "done" ? "ready" : "busy";
		emit("session_updated", chat.view.projectId, chat.view.id);
	};

	/** Files uploaded and not yet sent, by id. */
	const uploads = new Map<string, MessageFile>();
	const runTurn = (chat: Chat, text: string, fileIds: string[] = []) => {
		const files = fileIds.flatMap((id) => uploads.get(id) ?? []);
		const c = chat.conv;
		const turn: ConversationTurn = { id: `t${++n}-${c.latestSequence}`, state: "running", requestedAt: now(), anchorSequence: c.latestSequence + 1 };
		c.turns.push(turn);
		c.messages.push({ kind: "message", id: `u${turn.id}`, sequence: ++c.latestSequence, revision: 1, role: "user", origin: "human", text, streaming: false, createdAt: now(), turnId: turn.id, ...(files.length > 0 ? { files } : {}) });
		touch(chat, "working");
		const reply: ConversationMessage = { kind: "message", id: `r${turn.id}`, sequence: 0, revision: 1, role: "assistant", origin: "provider", text: "", streaming: true, createdAt: now(), turnId: turn.id };
		REPLY.forEach((chunk, i) => {
			chat.timers.push(setTimeout(() => {
				if (i === 0) {
					reply.sequence = ++c.latestSequence;
					c.messages.push(reply);
				}
				reply.text += chunk;
				reply.revision += 1;
				touch(chat);
			}, 400 + i * 350));
		});
		chat.timers.push(setTimeout(() => {
			reply.streaming = false;
			turn.state = "completed";
			c.usage = { contextUsed: Math.min(WINDOW, (c.usage?.contextUsed ?? 0) + 9_000), contextWindow: WINDOW };
			touch(chat, "idle");
		}, 400 + REPLY.length * 350));
	};

	/** Each chat's pull requests, once asked for: only the seeded chat starts with some. */
	const pulls = new Map<string, PullRequest[]>();

	const stopTimers = (chat: Chat) => {
		chat.timers.forEach(clearTimeout);
		chat.timers = [];
	};

	const ok = (status: number, body: unknown): DaemonResponse => ({ status, ok: status < 400, body });
	const notFound = () => ok(404, { error: "not_found", code: "SESSION_NOT_FOUND", message: "Unknown session" });

	return {
		/** A bot's chat, or one of its tasks (see preview-bots.ts): it answers like any chat, but no list has it. */
		add(id: string, name: string, kind: "bot" | "bot_task"): Chat {
			const conv: ConversationSnapshot = { conversationId: id, sessionId: id, controller: "ready", title: name, latestSequence: 0, turns: [], messages: [], activities: [], settings: {}, usage: null };
			const chat: Chat = { view: view(id, "", name), conv, timers: [] };
			chat.view.workspace = { kind, path: `/home/me/.orc/dev/data/bots/${id}`, state: "ready" };
			chats.set(id, chat);
			return chat;
		},
		remove(id: string): void {
			const chat = chats.get(id);
			if (chat) stopTimers(chat);
			chats.delete(id);
		},
		handle(req: DaemonRequest): DaemonResponse | null {
			const [path, query = ""] = req.path.split("?");
			const parts = path.split("/").slice(3).map(decodeURIComponent); // ["sessions", id?, ...]
			if (parts[0] === "agents" && parts[2] === "models" && req.method === "GET") return ok(200, { ...CATALOG, selected: {}, agentId: parts[1] });
			if (parts[0] === "attachments" && req.method === "POST") {
				const file: MessageFile = { id: `file-${++n}`, name: new URLSearchParams(query).get("name") ?? "file", size: (req.body as Uint8Array).byteLength };
				uploads.set(file.id, file);
				return ok(201, { file });
			}
			if (parts[0] !== "sessions") return null;
			if (parts.length === 1 && req.method === "GET") {
				const project = new URLSearchParams(query).get("project");
				const list = [...chats.values()].filter((c) => !c.view.workspace?.kind.startsWith("bot")).filter((c) => !project || c.view.projectId === project).map((c) => c.view).reverse();
				return ok(200, { sessions: list });
			}
			if (parts.length === 1 && req.method === "POST") {
				const body = req.body as { projectId?: string; kind?: string; prompt?: string; model?: string; permissionMode?: string; planMode?: boolean; files?: string[] };
				// A plain chat: no project, a folder of its own, as the daemon makes it.
				const plain = body.kind === "chat";
				const projectId = plain ? "" : (body.projectId ?? "");
				const id = plain ? `chat-${chats.size + 1}` : `${projectId.slice(0, 12)}-${chats.size + 2}`;
				const settings: TurnSettings = {};
				if (body.model) settings.model = body.model;
				if (body.permissionMode || body.planMode) settings.approvalMode = body.permissionMode ?? "default";
				if (body.planMode) settings.planMode = true;
				const conv: ConversationSnapshot = { conversationId: id, sessionId: id, controller: "ready", title: "", latestSequence: 0, turns: [], messages: [], activities: [], settings, usage: null };
				const chat: Chat = { view: view(id, projectId, body.prompt?.split(" ").slice(0, 4).join(" ") ?? ""), conv, timers: [] };
				chats.set(id, chat);
				emit("session_created", projectId, id);
				if (body.prompt || body.files?.length) runTurn(chat, body.prompt ?? "", body.files);
				return ok(201, { session: chat.view, promptBytes: body.prompt?.length ?? 0, systemPromptBytes: 0 });
			}
			const chat = chats.get(parts[1]);
			if (!chat) return notFound();
			if (parts.length === 2 && req.method === "GET") return ok(200, { session: chat.view });
			if (parts.length === 2 && req.method === "DELETE") {
				stopTimers(chat);
				for (const t of chat.conv.turns) if (t.state === "running") t.state = "cancelled";
				for (const m of chat.conv.messages) m.streaming = false;
				touch(chat, "terminated");
				chat.view.workspace = {
					kind: "worktree",
					path: chat.view.workspace?.path,
					state: "kept",
					note: "uncommitted changes",
				};
				return ok(200, { ok: true, sessionId: chat.view.id });
			}
			if (parts.length === 3 && parts[2] === "done") {
				if (req.method === "POST" && chat.view.isTerminated) return ok(409, { error: "conflict", code: "SESSION_TERMINATED", message: "This chat has ended." });
				// Archiving calls off a scheduled end, as the daemon does: the two are exclusive.
				const done = req.method === "POST";
				if (done !== Boolean(chat.view.doneAt) || (done && chat.view.endsAt)) {
					const busy = chat.view.status === "working" || chat.view.status === "needs_input";
					touch(chat, busy ? chat.view.status : done ? "done" : "idle");
					delete chat.view.endsAt;
					if (done) chat.view.doneAt ??= now();
					else delete chat.view.doneAt;
				}
				return ok(200, { session: chat.view });
			}
			if (parts.length === 3 && parts[2] === "finish") {
				if (chat.view.isTerminated) return ok(409, { error: "conflict", code: "SESSION_TERMINATED", message: "This chat has ended." });
				// Marking done unarchives, as the daemon does; taking it back leaves an open chat.
				const finish = req.method === "POST";
				if (finish !== Boolean(chat.view.endsAt) || (finish && chat.view.doneAt)) {
					const busy = chat.view.status === "working" || chat.view.status === "needs_input";
					touch(chat, busy ? chat.view.status : finish ? "done" : "idle");
					delete chat.view.doneAt;
					if (finish) {
						chat.view.endsAt ??= new Date(Date.now() + 12 * 3600_000).toISOString();
						if (!busy) chat.view.displayStatus = "Done";
					} else delete chat.view.endsAt;
				}
				return ok(200, { session: chat.view });
			}
			if (parts[2] === "pr" && parts.length === 3) {
				let prs = pulls.get(chat.view.id) ?? (chat.conv.turns[0]?.diff ? previewPulls() : []);
				if (req.method === "POST") {
					const number = Number(/(\d+)\/?$/.exec(String((req.body as { pr?: string })?.pr ?? ""))?.[1]);
					if (!number) return ok(400, { error: "bad_request", code: "INVALID_PR_REFERENCE", message: "Enter a pull request's link, or its number like #12." });
					if (!prs.some((pr) => pr.number === number)) prs.push(previewPull(number, "docs: explain the parser", {}));
				}
				if (req.method === "DELETE") {
					const url = new URLSearchParams(query).get("url");
					prs = prs.filter((pr) => pr.url !== url);
				}
				pulls.set(chat.view.id, prs);
				return ok(200, { sessionId: chat.view.id, prs: structuredClone(prs), linkedPrs: [] });
			}
			if (parts[2] === "workspace" && parts[3] === "git" && req.method === "GET") {
				if (parts.length === 4) return ok(200, previewGit(chat));
				const path = new URLSearchParams(query).get("path") ?? "";
				if (parts[4] === "commit" && parts.length === 5) {
					const git = previewGit(chat);
					const commit = git.commits.find((c) => c.sha === new URLSearchParams(query).get("sha"));
					if (!commit) return ok(404, { error: "not_found", code: "COMMIT_NOT_FOUND", message: "This chat's repository has no such commit." });
					const detail: GitCommitDetail = { ...commit, body: "The parser failed on input with nothing in it.\nReturn the default tree instead.", merge: false, files: git.files.map((f) => ({ ...f, status: f.status === "untracked" ? "added" : f.status })), filesTotal: git.filesTotal };
					return ok(200, detail);
				}
				const file = previewGit(chat).files.find((f) => f.path === path);
				const edit = previewFileDiff(chat.conv, path).edits[0];
				return ok(200, { path, status: file?.status, oldText: edit?.oldText, newText: edit?.status === "deleted" ? undefined : edit?.newText, omitted: file && !edit ? true : undefined });
			}
			if (parts[2] !== "conversation") return notFound();
			if (parts.length === 3) return ok(200, structuredClone(chat.conv));
			if (parts[3] === "models" && req.method === "GET") return ok(200, { ...CATALOG, selected: chat.conv.settings ?? {} });
			if (parts[3] === "file-diff" && req.method === "GET") {
				const params = new URLSearchParams(query);
				const path = params.get("path") ?? "";
				if (!path) return ok(400, { error: "bad_request", code: "WORKSPACE_PATH_REQUIRED", message: "path is required" });
				return ok(200, previewFileDiff(chat.conv, path, params.get("turnId") ?? undefined));
			}
			if (parts[3] === "settings" && req.method === "PATCH") {
				if (chat.view.isTerminated) return ok(409, { error: "conflict", code: "SESSION_TERMINATED", message: "This chat has ended." });
				const change = (req.body ?? {}) as TurnSettings;
				const next: TurnSettings = { ...chat.conv.settings };
				if (change.model) next.model = change.model;
				// Naming an approval mode leaves plan mode, as in the daemon.
				if (change.approvalMode !== undefined || change.planMode !== undefined) {
					next.approvalMode = change.approvalMode ?? "default";
					if (change.planMode) next.planMode = true;
					else delete next.planMode;
				}
				chat.conv.settings = next;
				touch(chat);
				return ok(200, next);
			}
			if (parts[3] === "messages") {
				const body = req.body as { text?: string; files?: string[] };
				const text = String(body?.text ?? "").trim();
				if (!text && !body?.files?.length) return ok(400, { error: "bad_request", code: "CHAT_MESSAGE_EMPTY", message: "The message is empty." });
				runTurn(chat, text, body.files);
				return ok(202, { duplicate: false, turnId: "preview", state: "queued" });
			}
			if (parts[3] === "interrupt") {
				const running = chat.conv.turns.find((t) => t.state === "running");
				if (!running) return ok(409, { error: "conflict", code: "CHAT_NO_ACTIVE_TURN", message: "No turn is running." });
				stopTimers(chat);
				running.state = "interrupted";
				for (const m of chat.conv.messages) m.streaming = false;
				for (const a of chat.conv.activities) if (a.status === "pending" || a.status === "running") a.status = "cancelled";
				touch(chat, "idle");
				return ok(204, null);
			}
			if (parts[3] === "approvals") {
				const approval = chat.conv.activities.find((a) => a.requestId === parts[4] && a.status === "pending");
				if (!approval) return ok(409, { error: "conflict", code: "CHAT_REQUEST_NOT_PENDING", message: "This request is no longer waiting for a decision." });
				const decision = (req.body as { decisionId?: string })?.decisionId ?? "";
				approval.status = "resolved";
				approval.detail = { ...approval.detail, decision };
				const turn = chat.conv.turns.find((t) => t.id === approval.turnId);
				const allowed = decision !== "reject";
				chat.conv.activities.push({ kind: "activity", id: `e${approval.id}`, sequence: ++chat.conv.latestSequence, revision: 1, activityKind: "file_change", status: allowed ? "completed" : "failed", summary: "Edit src/lib.rs", createdAt: now(), turnId: turn?.id });
				chat.conv.messages.push({ kind: "message", id: `d${approval.id}`, sequence: ++chat.conv.latestSequence, revision: 1, role: "assistant", origin: "provider", text: allowed ? "Added `parse_empty_input_returns_default` to `src/lib.rs`." : "Okay, I left `src/lib.rs` as it is.", streaming: false, createdAt: now(), turnId: turn?.id });
				if (turn) turn.state = "completed";
				touch(chat, "idle");
				return ok(204, null);
			}
			return notFound();
		},
	};
}

function previewPull(number: number, title: string, changes: Partial<PullRequest>): PullRequest {
	return {
		url: `https://github.com/me/orc/pull/${number}`,
		provider: "github",
		host: "github.com",
		repo: "me/orc",
		number,
		title,
		state: "open",
		author: "me",
		sourceBranch: "orchestrator/orc-1",
		targetBranch: "main",
		additions: 37,
		deletions: 3,
		ci: { state: "passing", checks: [{ name: "test", status: "passed" }] },
		review: { decision: "none" },
		mergeability: { state: "mergeable" },
		updatedAt: now(),
		source: "manual",
		observedAt: now(),
		...changes,
	};
}

/** Made-up pull requests, one in each state worth looking at. */
function previewPulls(): PullRequest[] {
	return [
		previewPull(12, "refactor: split the tokenizer out of lib.rs", { state: "merged", additions: 184, deletions: 171 }),
		previewPull(14, "fix(parser): return the default tree for empty input", {
			source: "branch",
			ci: { state: "failing", checks: [{ name: "test (windows)", status: "failed" }, { name: "lint", status: "passed" }] },
			review: { decision: "changes_requested" },
		}),
		previewPull(15, "test(parser): cover whitespace-only input", { ci: { state: "pending", checks: [{ name: "test", status: "in_progress" }] }, review: { decision: "review_required" } }),
	];
}

/** Made-up git state: the seeded chat has a few commits and some uncommitted files; a new one is clean. */
function previewGit(chat: Chat): WorkspaceGit {
	const files = (chat.conv.turns[0]?.diff?.files ?? []).slice(0, 5).map((f) => ({
		path: f.path.split(`/${chat.view.id}/`)[1] ?? f.path,
		status: f.status === "added" ? "untracked" : f.status,
		additions: f.additions,
		deletions: f.deletions,
	}));
	const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
	const commits = files.length
		? [
				{ sha: "9f3c1e7ab2d04c55", subject: "test(parser): cover empty and whitespace-only input", author: "me", at: ago(4), additions: 25, deletions: 0 },
				{ sha: "41d8a90be7730f12", subject: "fix(parser): return the default tree for empty input", author: "me", at: ago(22), additions: 12, deletions: 3 },
				{ sha: "c07b5512fe9a6d38", subject: "refactor: split the tokenizer out of lib.rs", author: "me", at: ago(51), additions: 184, deletions: 171 },
			]
		: [];
	return { branch: chat.view.branch, base: { ref: "refs/remotes/origin/main", sha: "0123abcd" }, files, filesTotal: files.length, commits, commitsTotal: commits.length };
}

/** Made-up edits for a file the seeded chat changed, shaped by its turn's counts. */
function previewFileDiff(conv: ConversationSnapshot, path: string, turnId?: string): FileDiffResponse {
	const same = (a: string, b: string) => a === b || a.endsWith(`/${b}`) || b.endsWith(`/${a}`);
	const edits: FileEdit[] = [];
	for (const turn of conv.turns) {
		if (turnId && turn.id !== turnId) continue;
		const file = turn.diff?.files.find((f) => same(f.path, path));
		if (!file) continue;
		const name = path.split("/").pop() ?? path;
		const at = turn.completedAt ?? turn.requestedAt;
		const lines = (n: number, word: string) => Array.from({ length: n }, (_, i) => `    ${word}_${i + 1}();\n`).join("");
		if (file.status === "added") {
			edits.push({ activityId: `${turn.id}-${name}`, turnId: turn.id, at, status: "added", newText: `// ${name}\n${lines(Math.max(0, file.additions - 1), "step")}` });
		} else if (file.status === "deleted") {
			edits.push({ activityId: `${turn.id}-${name}`, turnId: turn.id, at, status: "deleted", oldText: lines(file.deletions, "legacy"), newText: "" });
		} else {
			const context = "fn parse(input: &str) -> Result<Ast> {\n    let input = input.trim();\n";
			const tail = "    Ok(ast)\n}\n";
			edits.push({
				activityId: `${turn.id}-${name}-1`,
				turnId: turn.id,
				at,
				status: "modified",
				oldText: `${context}${lines(file.deletions, "old_check")}${tail}`,
				newText: `${context}    if input.is_empty() {\n        return Ok(Ast::default());\n    }\n${lines(Math.max(0, file.additions - 3), "new_check")}${tail}`,
			});
			if (file.additions > 10) {
				edits.push({ activityId: `${turn.id}-${name}-2`, turnId: turn.id, at, status: "modified", oldText: "use std::fmt;\n", newText: "use std::fmt;\nuse std::str::Chars;\n" });
			}
		}
	}
	return { path, turnId, edits };
}
