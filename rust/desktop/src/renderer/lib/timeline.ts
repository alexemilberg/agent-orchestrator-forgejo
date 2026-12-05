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
