import { describe, expect, it } from "vitest";
import type { ConversationActivity, ConversationMessage, SessionView } from "../../shared/bridge";
import { botLook, botPreview, botRows, botRowTime, botSections, botStep, isBotSession, resultOf, shownBot, startsRun, taskTime, toolLabel, type Bot, type BotTask } from "./bots";
import type { TimelineEntry } from "./timeline";

const time = (minute: number) => new Date(Date.UTC(2026, 11, 25, 12, minute)).toISOString();

const bot = (id: string, change: Partial<Bot> = {}, status = "idle"): Bot => ({
	id,
	name: id,
	role: "",
	instructions: "",
	color: "blue",
	shape: "circle",
	pinned: false,
	createdAt: time(0),
	unread: false,
	runningTasks: 0,
	waitingTasks: 0,
	session: { id, status } as SessionView,
	...change,
});
const said = (minute: number, text = "hi", role: "user" | "assistant" = "assistant") => ({ role, text, createdAt: time(minute) });

const message = (id: string, minute: number, change: Partial<ConversationMessage> = {}): TimelineEntry => ({
	key: id,
	at: minute,
	kind: "message",
	message: { kind: "message", id, sequence: minute, revision: 1, role: "assistant", origin: "provider", text: id, streaming: false, createdAt: time(minute), ...change },
});
const task = (id: string, minute: number, change: Partial<BotTask> = {}): BotTask => ({ id, botId: "b", title: id, instructions: "", state: "running", createdAt: time(minute), ...change });

describe("the list", () => {
	const bots = [bot("old", { lastMessage: said(1) }), bot("top", { pinned: true, role: "Monitoring" }), bot("late", { lastMessage: said(5) }), bot("new", { createdAt: time(3) })];

	it("puts pinned bots first, then the latest message or the newest bot", () => {
		expect(botSections(bots).map((s) => [s.title, s.bots.map((b) => b.id)])).toEqual([
			["Pinned", ["top"]],
			["Bots", ["late", "new", "old"]],
		]);
	});

	it("searches name and role, and drops empty sections", () => {
		expect(botSections(bots, " monitor ").map((s) => s.title)).toEqual(["Pinned"]);
		expect(botSections(bots, "nothing like it")).toEqual([]);
	});

	it("shows the first bot until one is picked, and the new-bot page when asked or when the bot is gone", () => {
		expect(shownBot(bots, undefined)?.id).toBe("top");
		expect(shownBot(bots, "late")?.id).toBe("late");
		expect(shownBot(bots, null)).toBeNull();
		expect(shownBot(bots, "removed")).toBeNull();
		expect(shownBot([], undefined)).toBeNull();
	});

	it("previews the last message as plain text, or what the bot does", () => {
		expect(botPreview(bot("a", { lastMessage: said(1, "Found **one**:\n\n- `atlas`: [full](https://x.y)\n- rest: fine") }))).toBe("Found one: atlas: full rest: fine");
		expect(botPreview(bot("a", { lastMessage: said(1, "go", "user") }))).toBe("You: go");
		expect(botPreview(bot("a", { lastMessage: said(1) }, "working"))).toBe("Working…");
		expect(botPreview(bot("a", { lastMessage: said(1), waitingTasks: 1 }, "working"))).toBe("Needs your OK");
		expect(botPreview(bot("a"))).toBe("No messages yet");
	});

	it("gives a look it does not know a plain face", () => {
		expect(botLook({ color: "plaid", shape: "blob" })).toEqual({ color: "gray", shape: "circle" });
		expect(botLook({ color: "teal", shape: "drop" })).toEqual({ color: "teal", shape: "drop" });
	});

	it("tells a bot's session from a project's chat", () => {
		expect(isBotSession("", "local:bot-3")).toBe(true);
		expect(isBotSession("", "local:chat-3")).toBe(false);
		expect(isBotSession("local:bot", "local:bot-3")).toBe(false);
	});
});

describe("the chat", () => {
	const result = '<task_result task="task-2" title="Look" status="completed">\nFound it.\n</task_result>';

	it("places tasks where they were started and marks where results came in", () => {
		const entries = [
			message("ask", 1, { role: "user", origin: "human" }),
			message("started", 4),
			message("result", 9, { role: "user", origin: "task", text: result }),
			message("told", 10),
		];
		const rows = botRows(entries, [task("later", 30), task("task-2", 3)]);
		expect(rows.map((r) => [r.kind, r.key])).toEqual([
			["entry", "ask"],
			["task", "task-2"],
			["entry", "started"],
			["result", "result"],
			["entry", "told"],
			["task", "later"],
		]);
		expect(rows[3]).toMatchObject({ taskId: "task-2", state: "completed" });
	});

	it("keeps time from running backwards when a message waited for its turn", () => {
		const rows = botRows([message("answer", 8), message("sent-earlier", 6, { role: "user", origin: "human" }), message("next", 9)], [task("t", 7)]);
		expect(rows.map((r) => r.key)).toEqual(["t", "answer", "sent-earlier", "next"]);
		expect(rows[2]!.at).toBe(Date.parse(time(8)));
	});

	it("shows a routine's run only by its result", () => {
		const run = { ...task("run", 1), routineId: "r" };
		expect(botRows([message("m", 2)], [run]).map((r) => r.key)).toEqual(["m"]);
	});

	it("leaves out steps that only handled tasks", () => {
		const step = (id: string, summary: string): TimelineEntry => ({ key: id, at: 1, kind: "activity", activity: { id, activityKind: "mcp_tool", status: "completed", summary, createdAt: time(1) } as ConversationActivity });
		const work = (key: string, ...items: TimelineEntry[]) => ({ key, kind: "work", items }) as TimelineEntry;
		const start = step("a", "mcp__orc__start_task");
		expect(botRows([start, work("only-tasks", start), work("mixed", start, step("b", "Search the web"))], []).map((r) => r.key)).toEqual(["mixed"]);
	});

	it("says once what the bot changed of its own, and nothing of what failed", () => {
		const step = (id: string, summary: string, status = "completed"): TimelineEntry => ({ key: id, at: 1, kind: "activity", activity: { id, activityKind: "mcp_tool", status, summary, createdAt: time(1) } as ConversationActivity });
		const work = (key: string, ...items: TimelineEntry[]) => ({ key, kind: "work", items }) as TimelineEntry;
		const [keep, search] = [step("a", "mcp__orc__remember"), step("b", "Search the web")];
		const rows = botRows([work("own", keep, keep), keep, step("no", "mcp__orc__create_routine", "failed"), work("mixed", search, step("r", "mcp__orc__create_routine"))], []);
		expect(rows.map((r) => (r.kind === "note" ? r.note.text : r.key))).toEqual(["Remembered something", "mixed", "Set up a routine"]);
	});

	it("never reads the user's own words as a result", () => {
		const typed = (message("m", 1, { role: "user", origin: "human", text: result }) as { message: ConversationMessage }).message;
		expect(resultOf(typed)).toBeNull();
	});

	it("starts a new run at the first row and after an hour", () => {
		const rows = [0, 10, 70, 129].map((m) => ({ at: Date.parse(time(m)) }));
		expect(rows.map((_, i) => startsRun(rows, i))).toEqual([true, false, true, false]);
	});

	it("puts a plugin's tool in words", () => {
		expect(toolLabel("mcp__github__create_issue")).toBe("GitHub: create issue");
		expect(toolLabel("mcp__notes__add")).toBe("Notes: add");
		expect(toolLabel("WebFetch(domain:svt.se)")).toBe("Web pages: svt.se");
		expect(toolLabel("Bash")).toBe("Bash");
	});

	it("names what a bot does", () => {
		const step = (summary: string, status = "running", activityKind = "mcp_tool") => ({ summary, status, activityKind }) as ConversationActivity;
		expect(botStep([])).toBe("Thinking");
		expect(botStep([step("Search the web")])).toBe("Search the web");
		expect(botStep([step("mcp__orc__start_task")])).toBe("Starting a task");
		expect(botStep([step("mcp__orc__remember")])).toBe("Remembering");
		expect(botStep([step("Search the web", "completed"), step("Thinking", "running", "reasoning")])).toBe("Thinking");
	});
});

describe("times", () => {
	const now = new Date(2026, 11, 25, 12).getTime();
	it("goes from yesterday to the weekday to the date", () => {
		expect(botRowTime(new Date(2026, 11, 24, 23).getTime(), now)).toBe("Yesterday");
		expect(botRowTime(new Date(2026, 11, 22, 1).getTime(), now)).toBe(new Date(2026, 11, 22).toLocaleDateString([], { weekday: "short" }));
		expect(botRowTime(new Date(2026, 11, 1).getTime(), now)).toBe(new Date(2026, 11, 1).toLocaleDateString([], { day: "numeric", month: "short" }));
	});
	it("says how long a task took", () => {
		expect(taskTime(task("t", 0, { finishedAt: time(0) }))).toBe("less than a minute");
		expect(taskTime(task("t", 0), Date.parse(time(12)))).toBe("12 min");
		expect(taskTime(task("t", 0, { finishedAt: time(80) }))).toBe("1 h 20 min");
		expect(taskTime(task("t", 0, { finishedAt: time(120) }))).toBe("2 h");
	});
});
