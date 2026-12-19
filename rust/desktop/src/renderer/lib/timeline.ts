import type { ConversationActivity, ConversationMessage, ConversationSnapshot, ConversationTurn } from "../../shared/bridge";
import { editedPaths } from "./inspector";

export type TimelineItem =
	| { key: string; at: number; kind: "message"; message: ConversationMessage }
	| { key: string; at: number; kind: "activity"; activity: ConversationActivity }
	| { key: string; at: number; kind: "turn-end"; turn: ConversationTurn };

/**
 * Messages and activities in sequence order, plus a note right after the last
 * item of each turn that did not complete (failed, interrupted, cancelled).
 *
 * A message sent while another turn runs is recorded at once, in the middle
 * of that turn's output, but the agent reads it only when its own turn
 * starts. So the user's message sits right before its turn's first reply,
 * a started turn with no reply yet keeps it at the bottom, and a message
 * still waiting is left out (see `queuedMessages`).
 */
export function buildTimeline(conversation: ConversationSnapshot | null): TimelineItem[] {
	if (!conversation) return [];
	const states = new Map(conversation.turns.map((t) => [t.id, t.state]));
	const queued = (m: ConversationMessage) => m.role === "user" && m.turnId !== undefined && states.get(m.turnId) === "queued";
	const items: TimelineItem[] = [
		...conversation.messages.filter((m) => !queued(m)).map((m): TimelineItem => ({ key: m.id, at: m.sequence, kind: "message", message: m })),
		...conversation.activities.map((a): TimelineItem => ({ key: a.id, at: a.sequence, kind: "activity", activity: a })),
	];
	// Where each turn's agent output begins.
	const firstReply = new Map<string, number>();
	for (const item of items) {
		const id = turnOf(item);
		if (id === undefined || isUserMessage(item)) continue;
		firstReply.set(id, Math.min(firstReply.get(id) ?? Infinity, item.at));
	}
	let end = items.reduce((max, i) => Math.max(max, i.at), 0);
	const prompts = items.filter((i) => isUserMessage(i) && i.message.turnId !== undefined).sort((a, b) => a.at - b.at);
	for (const item of prompts) {
		const id = turnOf(item)!;
		const reply = firstReply.get(id);
		// After the previous turn's end note (its last item + 0.5).
		if (reply !== undefined) item.at = reply - 0.25;
		else if (states.get(id) === "running") item.at = end += 1;
	}
	for (const turn of conversation.turns) {
		if (turn.state !== "failed" && turn.state !== "interrupted" && turn.state !== "cancelled") continue;
		const last = items.filter((i) => turnOf(i) === turn.id).reduce((max, i) => Math.max(max, i.at), turn.anchorSequence);
		items.push({ key: `end-${turn.id}`, at: last + 0.5, kind: "turn-end", turn });
	}
	return items.sort((a, b) => a.at - b.at);
}

/** Messages the agent has not read yet: their turns wait behind the running one. In the order they will run. */
export function queuedMessages(conversation: ConversationSnapshot | null): ConversationMessage[] {
	if (!conversation) return [];
	const waiting = new Set(conversation.turns.filter((t) => t.state === "queued").map((t) => t.id));
	return conversation.messages.filter((m) => m.role === "user" && m.turnId !== undefined && waiting.has(m.turnId)).sort((a, b) => a.sequence - b.sequence);
}

function isUserMessage(item: TimelineItem): item is Extract<TimelineItem, { kind: "message" }> {
	return item.kind === "message" && item.message.role === "user";
}

function turnOf(item: TimelineItem): string | undefined {
	if (item.kind === "message") return item.message.turnId;
	if (item.kind === "activity") return item.activity.turnId;
	return item.turn.id;
}

/**
 * A turn's tools, reasoning and the notes between them, held behind one
 * disclosure. The list stays open until the turn's answer is in.
 */
export type TimelineEntry =
	| TimelineItem
	| { key: string; kind: "work"; items: TimelineItem[] }
	| ToolGroup
	| { key: string; kind: "files"; turnId: string; files: TurnFile[] };

type ActivityItem = Extract<TimelineItem, { kind: "activity" }>;

/** Tool calls made one straight after another, shown as one row that opens to list them. */
export interface ToolGroup {
	key: string;
	kind: "tools";
	items: ActivityItem[];
}

/** A tool call: not reasoning, a plan, a decision or a system note. */
function isToolCall(item: TimelineItem): item is ActivityItem {
	if (item.kind !== "activity") return false;
	const kind = item.activity.activityKind;
	return kind !== "reasoning" && kind !== "plan" && kind !== "approval" && kind !== "system";
}

/**
 * Puts each run of two or more tool calls in a row into one group, so a long
 * stretch of work reads as a few lines. A single call, reasoning, notes and
 * decisions stay rows of their own.
 */
export function groupToolCalls<T extends TimelineEntry>(entries: readonly T[]): (T | ToolGroup)[] {
	const out: (T | ToolGroup)[] = [];
	let run: (T & ActivityItem)[] = [];
	const flush = () => {
		if (run.length === 1) out.push(run[0]!);
		else if (run.length > 1) out.push({ key: `tools:${run[0]!.key}`, kind: "tools", items: run });
		run = [];
	};
	for (const entry of entries) {
		if (entry.kind === "activity" && isToolCall(entry)) {
			run.push(entry as T & ActivityItem);
			continue;
		}
		flush();
		out.push(entry);
	}
	flush();
	return out;
}

/** One file a turn changed. Counts and status are absent when the agent reported only where it edited. */
export interface TurnFile {
	/** As the agent reported it: usually absolute. */
	path: string;
	status?: string;
	additions?: number;
	deletions?: number;
}

/**
 * The files a turn changed: the daemon's turn diff, or, for a turn without one
 * (edits that carried no diff, or chats from before it was recorded), the
 * paths its edit tools named. Failed and cancelled edits changed nothing.
 */
export function turnFiles(turn: ConversationTurn | undefined, activities: readonly ConversationActivity[]): TurnFile[] {
	if (turn?.diff?.files.length) {
		return turn.diff.files.map((f) => ({ path: f.path, status: f.status, additions: f.additions, deletions: f.deletions }));
	}
	const seen = new Map<string, TurnFile>();
	for (const a of activities) {
		if (a.activityKind !== "file_change" || a.status === "failed" || a.status === "cancelled") continue;
		for (const path of editedPaths(a)) if (!seen.has(path)) seen.set(path, { path });
	}
	return [...seen.values()];
}

/**
 * Folds a finished turn's working rows into one block, placed where that work
 * happened, and leaves the answer after it. A turn that is still producing
 * its answer keeps every row in the list. A finished turn that changed files
 * ends with their list.
 */
export function presentTimeline(items: readonly TimelineItem[], turns: readonly ConversationTurn[]): TimelineEntry[] {
	const byId = new Map(turns.map((turn) => [turn.id, turn]));
	// A turn's list goes after its last row, and covers all of its edits.
	const lastIndex = new Map<string, number>();
	const activitiesOf = new Map<string, ConversationActivity[]>();
	items.forEach((item, i) => {
		const id = turnOf(item);
		if (id === undefined) return;
		lastIndex.set(id, i);
		if (item.kind === "activity") activitiesOf.set(id, [...(activitiesOf.get(id) ?? []), item.activity]);
	});
	const out: TimelineEntry[] = [];
	let index = 0;
	while (index < items.length) {
		const id = turnOf(items[index]!);
		let end = index + 1;
		while (end < items.length && turnOf(items[end]!) === id) end += 1;
		const slice = items.slice(index, end);
		if (id === undefined) out.push(...slice);
		else out.push(...presentTurn(slice, byId.get(id), lastIndex.get(id) === end - 1 ? (activitiesOf.get(id) ?? []) : null));
		index = end;
	}
	return out;
}

/** What the folded block says about itself: thinking, tool calls, or that it worked. */
export function workLabel(items: readonly TimelineItem[]): string {
	let thought = false;
	let plan = false;
	let tools = 0;
	for (const item of items) {
		if (item.kind !== "activity") continue;
		const kind = item.activity.activityKind;
		if (kind === "reasoning") thought = true;
		else if (kind === "plan") plan = true;
		else if (isToolCall(item)) tools += 1;
	}
	const parts: string[] = [];
	if (thought) parts.push("Thought");
	if (tools === 1) parts.push("1 tool call");
	else if (tools > 1) parts.push(`${tools} tool calls`);
	if (parts.length > 0) return parts.join(" · ");
	return plan ? "Plan" : "Worked";
}

/** `activities`: all of the turn's, when this is its last stretch of rows; else null. */
function presentTurn(items: TimelineItem[], turn: ConversationTurn | undefined, activities: readonly ConversationActivity[] | null): TimelineEntry[] {
	const settled = Boolean(turn && turn.state !== "running" && turn.state !== "queued");
	// Until the answer is in, the work stays in the list, its runs of tool calls grouped.
	const folded = settled || trailingAnswerFinished(items) ? foldWork(items) : groupToolCalls(items);
	const files = settled && turn && activities ? turnFiles(turn, activities) : [];
	if (files.length === 0) return folded;
	const entry: TimelineEntry = { key: `files:${turn!.id}`, kind: "files", turnId: turn!.id, files };
	// Before the note on how a turn that did not complete ended, so that note stays last.
	const at = folded.at(-1)?.kind === "turn-end" ? folded.length - 1 : folded.length;
	return [...folded.slice(0, at), entry, ...folded.slice(at)];
}

function foldWork(items: TimelineItem[]): TimelineEntry[] {
	const keep = answerIndexes(items);
	const out: TimelineEntry[] = [];
	let group: TimelineItem[] = [];
	const flush = () => {
		if (group.length === 0) return;
		out.push({ key: `work:${group[0]!.key}`, kind: "work", items: group });
		group = [];
	};
	items.forEach((item, index) => {
		if (keep.has(index) || !isWork(item)) {
			flush();
			out.push(item);
		} else {
			group.push(item);
		}
	});
	flush();
	return out;
}

/** Tool calls, reasoning, plans and the assistant's notes in between. A decision still waiting, and a system note, stay put. */
function isWork(item: TimelineItem): boolean {
	if (item.kind === "turn-end") return false;
	if (item.kind === "message") return item.message.role === "assistant";
	if (item.activity.activityKind === "system") return false;
	if (item.activity.activityKind === "approval" && item.activity.status === "pending") return false;
	return true;
}

/**
 * The answer is the last assistant text, plus any assistant text run straight
 * into it. Notes and system rows between those messages are not a new answer.
 */
function answerIndexes(items: readonly TimelineItem[]): Set<number> {
	const keep = new Set<number>();
	let anchor = -1;
	for (let i = items.length - 1; i >= 0; i -= 1) {
		const item = items[i]!;
		if (item.kind === "message" && item.message.role === "assistant" && item.message.text.trim() !== "") {
			anchor = i;
			break;
		}
	}
	if (anchor < 0) return keep;
	keep.add(anchor);
	for (let i = anchor - 1; i >= 0; i -= 1) {
		const item = items[i]!;
		if (item.kind === "message" && item.message.role === "assistant") {
			keep.add(i);
			continue;
		}
		if (item.kind === "turn-end") continue;
		if (item.kind === "activity" && item.activity.activityKind === "system") continue;
		break;
	}
	return keep;
}

/** The turn's answer is sitting at the end and is no longer streaming. */
function trailingAnswerFinished(items: readonly TimelineItem[]): boolean {
	for (let i = items.length - 1; i >= 0; i -= 1) {
		const item = items[i]!;
		if (item.kind === "turn-end") continue;
		if (item.kind === "activity" && item.activity.activityKind === "system") continue;
		if (item.kind === "message" && item.message.role === "assistant") {
			return item.message.text.trim() !== "" && !item.message.streaming;
		}
		return false;
	}
	return false;
}
