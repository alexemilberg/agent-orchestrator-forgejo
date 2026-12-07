import type { ConversationSnapshot } from "../../shared/bridge";

/**
 * `next`, keeping every message, activity and turn of `prev` that has not
 * changed, and `prev` itself when nothing has. A streamed reply reloads the
 * whole conversation up to ten times a second; kept objects let memoized rows
 * skip rendering, so only what changed renders again.
 *
 * Messages and activities are compared by revision (the daemon bumps it on
 * every change); turns have none, and are small, so they compare by value.
 */
export function reuseUnchanged(prev: ConversationSnapshot | null, next: ConversationSnapshot): ConversationSnapshot {
	if (!prev || prev.sessionId !== next.sessionId) return next;
	const messages = reuse(prev.messages, next.messages, (a, b) => a.revision === b.revision);
	const activities = reuse(prev.activities, next.activities, (a, b) => a.revision === b.revision);
	const turns = reuse(prev.turns, next.turns, (a, b) => JSON.stringify(a) === JSON.stringify(b));
	if (messages === prev.messages && activities === prev.activities && turns === prev.turns && JSON.stringify(rest(prev)) === JSON.stringify(rest(next))) {
		return prev;
	}
	return { ...next, messages, activities, turns };
}

function rest(snapshot: ConversationSnapshot) {
	const { messages: _m, activities: _a, turns: _t, ...others } = snapshot;
	return others;
}

/** `next` with unchanged items taken from `prev`; `prev` itself when the lists match. */
function reuse<T extends { id: string }>(prev: T[], next: T[], same: (a: T, b: T) => boolean): T[] {
	const byId = new Map(prev.map((item) => [item.id, item]));
	let changed = prev.length !== next.length;
	const out = next.map((item, i) => {
		const old = byId.get(item.id);
		if (old && same(old, item)) {
			if (prev[i] !== old) changed = true;
			return old;
		}
		changed = true;
		return item;
	});
	return changed ? out : prev;
}
