import { useSyncExternalStore } from "react";
import type { ConversationActivity, ConversationMessage, SessionView } from "../../shared/bridge";
import type { TimelineEntry } from "./timeline";

// Bots as the daemon keeps them (`/bots`): each is one lasting conversation,
// and hands longer work to background tasks, sessions of their own.

export const BOT_COLORS = ["brown", "red", "orange", "amber", "green", "teal", "blue", "violet", "pink", "gray"] as const;
export type BotColor = (typeof BOT_COLORS)[number];

export const BOT_SHAPES = ["circle", "pebble", "square", "pill", "triangle", "hexagon", "cloud", "drop"] as const;
export type BotShape = (typeof BOT_SHAPES)[number];

export type BotStatus = "idle" | "working" | "waiting";

export interface BotLook {
	color: BotColor;
	shape: BotShape;
}

/** What the user decides about a bot. */
export interface BotFields {
	name: string;
	/** Its job in a few words, shown beside the name. */
	role: string;
	/** How it should work, in the user's words. */
	instructions: string;
	color: string;
	shape: string;
}

/** A bot as the daemon answers it; `id` is its session's, and qualified here. */
export interface Bot extends BotFields {
	id: string;
	pinned: boolean;
	createdAt: string;
	/** It said something the user has not seen. */
	unread: boolean;
	runningTasks: number;
	/** How many of those wait for the user to say yes or no. */
	waitingTasks: number;
	/** The newest thing the user or the bot said; its text may be cut. */
	lastMessage?: { role: "user" | "assistant"; text: string; createdAt: string };
	session: SessionView;
}

/** Work a bot handed out; `id` is its session's, and qualified here. */
export interface BotTask {
	id: string;
	botId: string;
	title: string;
	instructions: string;
	/** The routine (a schedule's id) it is a run of; missing for one the bot started. */
	routineId?: string;
	state: "running" | "completed" | "failed" | "stopped";
	/** The start of its answer, or why it failed. */
	result?: string;
	/** What it does right now. */
	step?: string;
	/** What it waits for the user to say yes or no to. */
	approvals?: ConversationActivity[];
	createdAt: string;
	finishedAt?: string;
}

/** Plugins whose name is not their id with a capital. */
const PLUGIN_NAMES: Record<string, string> = { github: "GitHub", calendarlink: "Calendar link", ssh: "Servers" };

/** A plugin's tool in words: `mcp__github__create_issue` is "GitHub: create issue", and a site's pages `WebFetch(domain:svt.se)` are "Web pages: svt.se". */
export function toolLabel(tool: string): string {
	const site = /^WebFetch\(domain:(.+)\)$/.exec(tool)?.[1];
	if (site) return `Web pages: ${site}`;
	const [, server, name] = /^mcp__(.+?)__(.+)$/.exec(tool) ?? [];
	if (!server || !name) return tool;
	return `${PLUGIN_NAMES[server] ?? server[0]!.toUpperCase() + server.slice(1)}: ${name.replaceAll("_", " ")}`;
}

export interface BotPluginField {
	id: string;
	label: string;
	placeholder: string;
	help: string;
	/** A token or password: the daemon keeps it and never sends it back. */
	secret?: boolean;
}

/** A set of tools a bot can be given, and what this bot has of it. */
export interface BotPlugin {
	id: string;
	name: string;
	about: string;
	/** What the user fills in for it. */
	fields: BotPluginField[];
	added: boolean;
	/** By field id, on one the bot has; secret fields are left out. */
	settings?: Record<string, string>;
	/** Why it does not work on the bot's computer now. */
	problem?: string;
}

/** A tool the user lets a bot use without asking. */
export interface BotGrant {
	tool: string;
	createdAt: string;
}

/** One thing a bot remembers. */
export interface BotMemory {
	id: number;
	text: string;
	createdAt: string;
	updatedAt: string;
}

/** The longest a bot's fields can be (the daemon's limits). */
export const MAX_BOT_NAME = 40;
export const MAX_BOT_ROLE = 200;
export const MAX_BOT_INSTRUCTIONS = 8000;
export const MAX_BOT_MEMORY = 500;

export const BOT_SUGGESTIONS: { name: string; role: string; description: string; instructions: string; look: BotLook }[] = [
	{
		name: "Scout",
		role: "Research",
		description: "Digs into a question and comes back with sources",
		instructions: "Look at several independent sources before you answer. Start with the answer, then what backs it up, with links. Say what you are unsure of.",
		look: { color: "blue", shape: "drop" },
	},
	{
		name: "Bargain",
		role: "Shopping research",
		description: "Compares products and prices before you buy",
		instructions: "Ask what I need it for and my budget if I haven't said. Compare a few real options in a table with prices and links, and tell me which one you would pick and why.",
		look: { color: "orange", shape: "hexagon" },
	},
	{
		name: "Redline",
		role: "Editing",
		description: "Tightens your texts and explains the changes",
		instructions: "Keep my voice and my meaning. Give me the edited text first, then the few changes that matter most and why.",
		look: { color: "pink", shape: "cloud" },
	},
	{
		name: "Compass",
		role: "Trip planning",
		description: "Plans trips day by day, with times and links",
		instructions: "Check opening hours and travel times instead of guessing. Plan day by day, leave room to breathe, and keep the plan in a file so we can change it later.",
		look: { color: "green", shape: "pebble" },
	},
];

/** The bot's face; a colour or shape this app does not know becomes a plain one. */
export function botLook(bot: Pick<Bot, "color" | "shape">): BotLook {
	return {
		color: BOT_COLORS.find((c) => c === bot.color) ?? "gray",
		shape: BOT_SHAPES.find((s) => s === bot.shape) ?? "circle",
	};
}

export function botStatus(bot: Pick<Bot, "session" | "waitingTasks">): BotStatus {
	if (bot.waitingTasks > 0) return "waiting";
	return bot.session.status === "working" ? "working" : bot.session.status === "needs_input" ? "waiting" : "idle";
}

// ── Which bot is on screen ──────────────────────────────────────────────────

/** Undefined: none was picked yet, so the first shows. Null: the page that makes a new one. */
export type SelectedBot = string | null | undefined;

let selected: SelectedBot;
const listeners = new Set<() => void>();

export function selectBot(id: SelectedBot): void {
	selected = id;
	listeners.forEach((l) => l());
}

export function useSelectedBot(): SelectedBot {
	return useSyncExternalStore(
		(l) => {
			listeners.add(l);
			return () => listeners.delete(l);
		},
		() => selected,
	);
}

/** The bot to show; null for the new-bot page. */
export function shownBot(bots: Bot[], id: SelectedBot): Bot | null {
	if (id === null) return null;
	return bots.find((b) => b.id === id) ?? (id === undefined ? (botSections(bots)[0]?.bots[0] ?? null) : null);
}

/** Whether a session's (qualified) id is a bot's: only bots without a project are numbered so. */
export function isBotSession(projectId: string, sessionId: string): boolean {
	return projectId === "" && /(?:^|:)bot-\d+$/.test(sessionId);
}

// ── The list ────────────────────────────────────────────────────────────────

const lastAt = (bot: Bot) => Date.parse(bot.lastMessage?.createdAt ?? bot.createdAt);

/** The sidebar's sections: pinned bots, then the rest, the latest message first. Search looks at name and role. */
export function botSections(bots: Bot[], query = ""): { title: string; bots: Bot[] }[] {
	const q = query.trim().toLowerCase();
	const found = bots.filter((b) => !q || [b.name, b.role].some((t) => t.toLowerCase().includes(q))).sort((a, b) => lastAt(b) - lastAt(a));
	return [
		{ title: "Pinned", bots: found.filter((b) => b.pinned) },
		{ title: "Bots", bots: found.filter((b) => !b.pinned) },
	].filter((s) => s.bots.length > 0);
}

/** The second line of a bot's row: what it is doing, or its last message as plain text. */
export function botPreview(bot: Bot): string {
	const status = botStatus(bot);
	if (status === "waiting") return "Needs your OK";
	if (status === "working") return "Working…";
	const last = bot.lastMessage;
	if (!last) return "No messages yet";
	const text = last.text
		.replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
		.replace(/[*`]/g, "")
		.replace(/\s*\n[\s-]*/g, " ");
	return last.role === "user" ? `You: ${text}` : text;
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

const startOfDay = (at: number) => new Date(at).setHours(0, 0, 0, 0);
const daysAgo = (at: number, now: number) => Math.round((startOfDay(now) - startOfDay(at)) / DAY);
const clock = (at: number) => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** A row's time: the clock today, then "Yesterday", the weekday, the date. */
export function botRowTime(at: number, now = Date.now()): string {
	const days = daysAgo(at, now);
	if (days <= 0) return clock(at);
	if (days === 1) return "Yesterday";
	if (days < 7) return new Date(at).toLocaleDateString([], { weekday: "short" });
	return new Date(at).toLocaleDateString([], { day: "numeric", month: "short" });
}

/** The time over a run of messages, e.g. "Yesterday 14:02". */
export function botStamp(at: number, now = Date.now()): string {
	return daysAgo(at, now) <= 0 ? `Today ${clock(at)}` : `${botRowTime(at, now)} ${clock(at)}`;
}

// ── The chat ────────────────────────────────────────────────────────────────

export type BotRow =
	| { key: string; at: number; kind: "entry"; entry: TimelineEntry }
	| { key: string; at: number; kind: "task"; task: BotTask }
	/** A task's result reached the bot. */
	| { key: string; at: number; kind: "result"; taskId: string; state: string }
	/** The bot changed something of its own that the user can look at. */
	| { key: string; at: number; kind: "note"; note: BotNote };

export interface BotNote {
	text: string;
	/** Where it is to be seen. */
	about: "memory" | "routines";
}

/** The task a message brought the result of; null for one of the user's. */
export function resultOf(message: ConversationMessage): { taskId: string; state: string } | null {
	if (message.role !== "user" || message.origin !== "task") return null;
	const tag = /^<task_result task="([^"]+)"[^>]* status="([^"]+)">/.exec(message.text);
	return { taskId: tag?.[1] ?? "", state: tag?.[2] ?? "completed" };
}

/** orc's own tools, by the names Claude Code gives them: what the bot is doing with each, and what it did that is worth a line in the chat. */
const OWN_TOOLS = new Map<string, { doing: string; done?: BotNote }>([
	["mcp__orc__start_task", { doing: "Starting a task" }],
	["mcp__orc__check_task", { doing: "Checking on its tasks" }],
	["mcp__orc__message_task", { doing: "Writing to a task" }],
	["mcp__orc__stop_task", { doing: "Stopping a task" }],
	["mcp__orc__remember", { doing: "Remembering", done: { text: "Remembered something", about: "memory" } }],
	["mcp__orc__forget", { doing: "Forgetting", done: { text: "Forgot something", about: "memory" } }],
	["mcp__orc__list_routines", { doing: "Looking at its routines" }],
	["mcp__orc__create_routine", { doing: "Setting up a routine", done: { text: "Set up a routine", about: "routines" } }],
	["mcp__orc__change_routine", { doing: "Changing a routine", done: { text: "Changed a routine", about: "routines" } }],
	["mcp__orc__delete_routine", { doing: "Deleting a routine", done: { text: "Deleted a routine", about: "routines" } }],
]);

/** A step that only used orc's own tools: cards and notes tell it already. */
function isOwnStep(entry: TimelineEntry): boolean {
	if (entry.kind === "activity") return entry.activity.activityKind !== "approval" && OWN_TOOLS.has(entry.activity.summary);
	return (entry.kind === "tools" || entry.kind === "work") && entry.items.length > 0 && entry.items.every(isOwnStep);
}

/** What a step changed of the bot's own, each kind of change once. */
function notesOf(entry: TimelineEntry): BotNote[] {
	if (entry.kind === "tools" || entry.kind === "work") return [...new Set(entry.items.flatMap(notesOf))];
	if (entry.kind !== "activity" || entry.activity.status !== "completed") return [];
	const done = OWN_TOOLS.get(entry.activity.summary)?.done;
	return done ? [done] : [];
}

function entryTime(entry: TimelineEntry): number | null {
	switch (entry.kind) {
		case "message":
			return Date.parse(entry.message.createdAt);
		case "activity":
			return Date.parse(entry.activity.createdAt);
		case "turn-end":
			return Date.parse(entry.turn.completedAt ?? entry.turn.requestedAt);
		case "work":
		case "tools":
			return entry.items[0] ? entryTime(entry.items[0]) : null;
		case "files":
			return null;
	}
}

function entryRow(entry: TimelineEntry, at: number): BotRow {
	const result = entry.kind === "message" ? resultOf(entry.message) : null;
	return result ? { key: entry.key, at, kind: "result", ...result } : { key: entry.key, at, kind: "entry", entry };
}

/**
 * The bot's chat as it is shown: what was said, the tasks where they were
 * started (a routine's runs only once they have a result), and a line where a result
 * came in or the bot changed its memory or routines. The bot's own steps are left to
 * the timeline's folded work; a list of changed files has no place here.
 */
export function botRows(entries: readonly TimelineEntry[], tasks: readonly BotTask[]): BotRow[] {
	const rows: BotRow[] = [];
	const waiting = tasks.filter((t) => !t.routineId).sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt));
	const placeTasks = (before: number) => {
		while (waiting[0] && Date.parse(waiting[0].createdAt) < before) {
			const task = waiting.shift()!;
			rows.push({ key: task.id, at: Date.parse(task.createdAt), kind: "task", task });
		}
	};
	let at = 0;
	for (const entry of entries) {
		if (entry.kind === "files") continue;
		const notes = notesOf(entry);
		const own = isOwnStep(entry);
		if (own && notes.length === 0) continue;
		// A message that waited for its turn is older than what is above it.
		at = Math.max(at, entryTime(entry) ?? at);
		placeTasks(at);
		if (!own) rows.push(entryRow(entry, at));
		for (const note of notes) {
			// Said twice in a row, it is one line.
			const last = rows.at(-1);
			if (last?.kind !== "note" || last.note !== note) rows.push({ key: `${entry.key}-${note.text}`, at, kind: "note", note });
		}
	}
	placeTasks(Number.POSITIVE_INFINITY);
	return rows;
}

/** Whether a row starts a new run: the first one, or an hour after the last. */
export function startsRun(rows: readonly { at: number }[], index: number): boolean {
	return index === 0 || rows[index]!.at - rows[index - 1]!.at >= HOUR;
}

/** What a bot does right now, from its latest step. */
export function botStep(activities: readonly ConversationActivity[]): string {
	const step = [...activities].reverse().find((a) => a.status === "running" || a.status === "pending");
	if (!step || step.activityKind === "reasoning" || !step.summary) return "Thinking";
	return OWN_TOOLS.get(step.summary)?.doing ?? step.summary;
}

/** `3 min`, `1 h 20 min`: how long a task ran or has been running. */
export function taskTime(task: BotTask, now = Date.now()): string {
	const minutes = Math.floor(((task.finishedAt ? Date.parse(task.finishedAt) : now) - Date.parse(task.createdAt)) / MINUTE);
	if (minutes < 1) return "less than a minute";
	if (minutes < 60) return `${minutes} min`;
	return `${Math.floor(minutes / 60)} h${minutes % 60 ? ` ${minutes % 60} min` : ""}`;
}
