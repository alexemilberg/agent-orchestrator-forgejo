import type { ConversationActivity, ConversationMessage, ConversationSnapshot, ConversationTurn } from "../../shared/bridge";

export type TimelineItem =
	| { key: string; at: number; kind: "message"; message: ConversationMessage }
	| { key: string; at: number; kind: "activity"; activity: ConversationActivity }
	| { key: string; at: number; kind: "turn-end"; turn: ConversationTurn };

/**
 * Messages and activities in sequence order, plus a note right after the last
 * item of each turn that did not complete (failed, interrupted, cancelled).
 */
export function buildTimeline(conversation: ConversationSnapshot | null): TimelineItem[] {
	if (!conversation) return [];
	const items: TimelineItem[] = [
		...conversation.messages.map((m): TimelineItem => ({ key: m.id, at: m.sequence, kind: "message", message: m })),
		...conversation.activities.map((a): TimelineItem => ({ key: a.id, at: a.sequence, kind: "activity", activity: a })),
	];
	for (const turn of conversation.turns) {
		if (turn.state !== "failed" && turn.state !== "interrupted" && turn.state !== "cancelled") continue;
		const last = items.filter((i) => turnOf(i) === turn.id).reduce((max, i) => Math.max(max, i.at), turn.anchorSequence);
		items.push({ key: `end-${turn.id}`, at: last + 0.5, kind: "turn-end", turn });
	}
	return items.sort((a, b) => a.at - b.at);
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
export type TimelineEntry = TimelineItem | { key: string; kind: "work"; items: TimelineItem[] };

/**
 * Folds a finished turn's working rows into one block, placed where that work
 * happened, and leaves the answer after it. A turn that is still producing
 * its answer keeps every row in the list.
 */
export function presentTimeline(items: readonly TimelineItem[], turns: readonly ConversationTurn[]): TimelineEntry[] {
	const byId = new Map(turns.map((turn) => [turn.id, turn]));
	const out: TimelineEntry[] = [];
	let index = 0;
	while (index < items.length) {
		const id = turnOf(items[index]!);
		let end = index + 1;
		while (end < items.length && turnOf(items[end]!) === id) end += 1;
		const slice = items.slice(index, end);
		if (id === undefined) out.push(...slice);
		else out.push(...presentTurn(slice, byId.get(id)));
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
		else if (kind !== "approval" && kind !== "system") tools += 1;
	}
	const parts: string[] = [];
	if (thought) parts.push("Thought");
	if (tools === 1) parts.push("1 tool call");
	else if (tools > 1) parts.push(`${tools} tool calls`);
	if (parts.length > 0) return parts.join(" · ");
	return plan ? "Plan" : "Worked";
}

function presentTurn(items: TimelineItem[], turn: ConversationTurn | undefined): TimelineEntry[] {
	const settled = Boolean(turn && turn.state !== "running" && turn.state !== "queued");
	if (!settled && !trailingAnswerFinished(items)) return items;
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
