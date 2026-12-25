// The preview bridge's bots (see bridge.ts): `/api/v1/bots` in memory. One
// seeded bot shows a finished and a running task. A bot answers with the
// preview chats' reply, and starts no tasks of its own.

import type { ConversationSnapshot, DaemonRequest, DaemonResponse } from "../shared/bridge";
import { BOT_SUGGESTIONS, type Bot, type BotMemory, type BotTask } from "./lib/bots";
import type { Chat, createPreviewChats } from "./preview-chats";

type Emit = (type: string, sessionId: string) => void;
type Kept = Omit<Bot, "unread" | "runningTasks" | "waitingTasks" | "lastMessage" | "session"> & { read: number; chat: Chat };

const reply = (status: number, body: unknown): DaemonResponse => ({ status, ok: status < 400, body });
const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();

export function createPreviewBots(emit: Emit, chats: ReturnType<typeof createPreviewChats>, seeded: boolean) {
	const bots = new Map<string, Kept>();
	const tasks: BotTask[] = [];
	/** Whether a bot has the Forgejo plugin, and where. */
	let forgejo: Record<string, string> | null = null;
	/** The GitHub plugin's setting; null: no bot has it. */
	let repos: string | null = seeded ? "acme/app, acme/web" : null;
	const grants = new Set(seeded ? ["mcp__github__add_comment"] : []);
	const memories = new Map<string, BotMemory[]>();
	let n = 0;

	const add = (fields: Partial<Bot>, createdAt = ago(0)): Kept => {
		const id = `bot-${++n}`;
		const bot: Kept = { id, name: "", role: "", instructions: "", color: "blue", shape: "circle", pinned: false, createdAt, read: 0, ...fields, chat: chats.add(id, fields.name ?? "", "bot") };
		bots.set(id, bot);
		return bot;
	};
	const addTask = (bot: Kept, title: string, instructions: string, state: BotTask["state"], started: number, rest: Partial<BotTask>) => {
		const id = `task-${++n}`;
		const chat = chats.add(id, title, "bot_task");
		tasks.push({ id, botId: bot.id, title, instructions, state, createdAt: ago(started), ...rest });
		return chat;
	};
	/** Adds one finished turn, `minutes` ago: what was said, a step, and the answer. */
	const talk = (c: ConversationSnapshot, minutes: number, text: string, answer: string | null, step?: string, origin = "human") => {
		const at = ago(minutes);
		const base = { revision: 1, createdAt: at, turnId: `t${++c.latestSequence}` };
		c.turns.push({ id: base.turnId, state: answer === null ? "running" : "completed", requestedAt: at, startedAt: at, completedAt: answer === null ? undefined : at, anchorSequence: c.latestSequence + 1 });
		c.messages.push({ ...base, kind: "message", id: `m${c.latestSequence + 1}`, sequence: ++c.latestSequence, role: "user", origin, text, streaming: false });
		if (step) c.activities.push({ ...base, kind: "activity", id: `a${c.latestSequence + 1}`, sequence: ++c.latestSequence, activityKind: "mcp_tool", status: answer === null ? "running" : "completed", summary: step });
		if (answer !== null) c.messages.push({ ...base, kind: "message", id: `m${c.latestSequence + 1}`, sequence: ++c.latestSequence, role: "assistant", origin: "provider", text: answer, streaming: false });
	};

	if (seeded) {
		const [scout, , redline] = BOT_SUGGESTIONS;
		const bot = add({ ...scout, ...scout!.look, pinned: true }, ago(200));
		const c = bot.chat.conv;
		talk(c, 190, "Which quiet dishwashers are worth it under 800 euro?", "I started on that in the background. Ask me anything else meanwhile.", "mcp__orc__start_task");
		const result = "Two stand out:\n\n| Model | Noise | Price |\n| --- | --- | --- |\n| Example A | 40 dB | €749 |\n| Example B | 42 dB | €629 |";
		const done = addTask(bot, "Compare quiet dishwashers", "Compare dishwashers under 800 euro by noise and price.", "completed", 189, { finishedAt: ago(181), result });
		talk(done.conv, 189, "Compare dishwashers under 800 euro by noise and price.", result, "Searched for quiet dishwashers");
		memories.set(
			bot.id,
			["Kitchen counter is 82 cm high.", "Wants prices with delivery and installation, in euro.", "Prefers quiet over cheap: under 43 dB."].map((text) => ({ id: ++n, text, createdAt: ago(187), updatedAt: ago(187) })),
		);
		talk(c, 187, "Do they fit under a 82 cm counter?", "Most do: standard built-in ones are 81.5 cm high and have feet you can adjust.", "mcp__orc__remember");
		talk(c, 181, `<task_result task="${done.view.id}" title="Compare quiet dishwashers" status="completed">\n${result}\n</task_result>`, `The comparison is done. ${result}\n\nI would take **Example B**: 2 dB is hard to hear, and it is €120 less.`, undefined, "task");
		talk(c, 6, "Now find out who installs them here, and what that costs.", "On it. I'll write when I have prices.", "mcp__orc__start_task");
		const running = addTask(bot, "Find installers and prices", "Find local installers and what they charge.", "running", 5, { step: "Searching the web for installation prices" });
		talk(running.conv, 5, "Find local installers and what they charge.", null, "Searching the web for installation prices");
		running.conv.controller = "busy";
		// `?asks`: that task waits for a yes.
		if (new URLSearchParams(location.search).has("asks")) {
			const options = [
				{ id: "allow", name: "Allow", kind: "allow_once" },
				{ id: "allow_always", name: "Always allow", kind: "allow_always" },
				{ id: "reject", name: "Deny", kind: "reject_once" },
			];
			const preview = "The installer page lists **two** prices for the same job.\n\nSteps:\n1. Open the price page\n2. Compare it with the quote";
			tasks.at(-1)!.approvals = [{ kind: "activity", id: "ask", sequence: 1, revision: 1, activityKind: "approval", status: "pending", summary: "open an issue in acme/app: Two prices for one job", createdAt: ago(1), requestId: "ask", detail: { options, preview } }];
		}
		bot.read = c.latestSequence;
		const second = add({ ...redline, ...redline!.look }, ago(1500));
		talk(second.chat.conv, 1450, "Shorten this: we are writing to inform you that the office will be closed.", "**The office is closed.**\n\nI cut the lead-in: the reader needs only the news.");
	}

	const answer = ({ read, chat, ...bot }: Kept): Bot => {
		const c = chat.conv;
		const said = c.messages.filter((m) => m.origin !== "task" && m.text).at(-1);
		return {
			...bot,
			unread: c.messages.some((m) => m.role === "assistant" && m.sequence > read),
			runningTasks: tasks.filter((t) => t.botId === bot.id && t.state === "running").length,
			waitingTasks: tasks.filter((t) => t.botId === bot.id && t.state === "running" && t.approvals?.length).length,
			...(said ? { lastMessage: { role: said.role as "user" | "assistant", text: said.text.slice(0, 300), createdAt: said.createdAt } } : {}),
			session: chat.view,
		};
	};

	return {
		handle(req: DaemonRequest): DaemonResponse | null {
			const [, , , root, id, sub, taskId] = req.path.split("?")[0]!.split("/").map(decodeURIComponent);
			if (root !== "bots") return null;
			if (!id) {
				if (req.method === "GET") return reply(200, { bots: [...bots.values()].map(answer) });
				const bot = add(req.body as Partial<Bot>);
				emit("bot_created", bot.id);
				return reply(201, { bot: answer(bot) });
			}
			const bot = bots.get(id);
			if (!bot) return reply(404, { error: "not_found", code: "BOT_NOT_FOUND", message: "Unknown bot" });
			if (sub === "tasks" && req.method === "GET") return reply(200, { tasks: tasks.filter((t) => t.botId === id).reverse() });
			if (sub === "plugins") {
				const { token: _, ...given } = (req.body as { settings?: Record<string, string> } | undefined)?.settings ?? {};
				if (taskId === "forgejo") forgejo = req.method === "PUT" ? given : null;
				else if (req.method === "PUT") repos = (req.body as { settings: { repos: string } }).settings.repos;
				else if (req.method === "DELETE") repos = null;
				const fields = [{ id: "repos", label: "Repositories", placeholder: "owner/name, owner/other", help: "Leave it empty for every repository your GitHub login can see." }];
				const server = [
					{ id: "server", label: "Server", placeholder: "https://codeberg.org", help: "Use https, unless it is on your own network." },
					{ id: "token", label: "Access token", placeholder: "", secret: true, help: "Make one on the server under Settings, Applications. It needs user: read, repository and issue: read and write. orc keeps it on the daemon's computer." },
					{ id: "repos", label: "Repositories", placeholder: "owner/name, owner/other", help: "Leave it empty for every repository the token can see." },
				];
				const about = "Read issues, pull requests, code and checks. Asks before it comments, reviews or opens issues.";
				return reply(200, { plugins: [{ id: "github", name: "GitHub", about, fields, added: repos !== null, ...(repos === null ? {} : { settings: { repos } }) }, { id: "forgejo", name: "Forgejo", about: "Read issues, pull requests, code and checks on a Forgejo or Gitea server. Asks before it comments, reviews or opens issues.", fields: server, added: forgejo !== null, ...(forgejo ? { settings: forgejo } : {}) }] });
			}
			if (sub === "grants") {
				if (req.method === "DELETE") grants.delete(taskId!);
				return reply(200, { grants: [...grants].map((tool) => ({ tool, createdAt: ago(0) })) });
			}
			if (sub === "memories") {
				const kept = memories.get(id) ?? [];
				const text = (req.body as { text?: string } | undefined)?.text ?? "";
				const memory = kept.find((m) => String(m.id) === taskId);
				if (req.method === "GET") return reply(200, { memories: kept });
				if (req.method === "POST") memories.set(id, [...kept, { id: ++n, text, createdAt: ago(0), updatedAt: ago(0) }]);
				else if (!memory) return reply(404, { error: "not_found", code: "MEMORY_NOT_FOUND", message: "This bot has no such memory" });
				else memories.set(id, req.method === "DELETE" ? kept.filter((m) => m !== memory) : kept.map((m) => (m === memory ? { ...m, text } : m)));
				emit("bot_updated", id);
				return reply(200, { memory });
			}
			if (sub === "tasks") {
				const task = tasks.find((t) => t.id === taskId);
				if (!task) return reply(404, { error: "not_found", code: "TASK_NOT_FOUND", message: "Unknown task" });
				if (task.state === "running") Object.assign(task, { state: "stopped", finishedAt: ago(0), step: undefined });
				emit("bot_updated", id);
				return reply(200, { task });
			}
			if (req.method === "DELETE") {
				for (const t of tasks.filter((t) => t.botId === id)) chats.remove(t.id);
				chats.remove(id);
				bots.delete(id);
				emit("bot_deleted", id);
				return reply(204, null);
			}
			if (req.method === "PATCH") {
				const { readSequence, ...changes } = req.body as Partial<Bot> & { readSequence?: number };
				Object.assign(bot, changes);
				if (readSequence) bot.read = Math.max(bot.read, Math.min(readSequence, bot.chat.conv.latestSequence));
				emit("bot_updated", id);
			}
			return reply(200, { bot: answer(bot) });
		},
	};
}
