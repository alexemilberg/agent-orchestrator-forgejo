import type { ConversationActivity, ConversationSnapshot, ConversationTurn, DiffFile, SessionView } from "../../shared/bridge";
import { endsAtLabel } from "./ended-chats";

/**
 * What the chat's right rail shows, worked out from the conversation snapshot
 * and the session (after the main app's session inspector). Everything here
 * is already in the snapshot; the rail needs no endpoint of its own.
 */

export type ChatStatusTone = "working" | "waiting" | "starting" | "idle" | "asleep" | "ended";

export interface ChatStatus {
	tone: ChatStatusTone;
	label: string;
	/** One line on what that means for the reader, when it is not obvious. */
	hint?: string;
}

/** The newest turn, for the Current turn section. */
export interface TurnSummary {
	id: string;
	state: string;
	/** When it started running (or was asked for, while it waits its turn). */
	startedAt: string;
	completedAt?: string;
	/** Tool calls in this turn: commands, edits, other tools. */
	tools: number;
	running: boolean;
}

export interface PlanSummary {
	entries: { content: string; status: string }[];
	done: number;
	total: number;
}

export interface ChangedFile {
	/** Relative to the chat's worktree when it is inside it. */
	path: string;
	edits: number;
	/** The newest edit is still running. */
	running: boolean;
	/** `added`, `modified`, `deleted` or `renamed`, when the edits carried a diff. */
	status?: string;
	/** Lines added and removed over all its edits, when they carried a diff. */
	additions?: number;
	deletions?: number;
}

export type FeedTone = "now" | "good" | "warn" | "bad" | "neutral";

export interface FeedEvent {
	key: string;
	/** The activity to scroll to in the chat, when there is one. */
	activityId?: string;
	kind: "command" | "file_change" | "mcp_tool" | "approval" | "turn";
	label: string;
	tone: FeedTone;
	at: string;
}

export interface InspectorModel {
	status: ChatStatus;
	turn: TurnSummary | null;
	turnCount: number;
	plan: PlanSummary | null;
	files: ChangedFile[];
	commands: number;
	/** Newest first. */
	feed: FeedEvent[];
	/** All feed events, of which `feed` shows the newest {@link FEED_LIMIT}. */
	feedTotal: number;
}

/** The rail shows only the newest few; the chat has the rest. */
export const FEED_LIMIT = 5;

const TOOL_KINDS = new Set(["command", "file_change", "mcp_tool"]);
const ENDED_TURN = new Set(["completed", "failed", "interrupted", "cancelled"]);

export function chatStatus(session: SessionView, conversation: ConversationSnapshot | null): ChatStatus {
	if (session.isTerminated) return { tone: "ended", label: "Done", hint: "This chat is done: the agent has stopped." };
	if (session.provisionError) return { tone: "ended", label: "Did not start", hint: "The agent could not be started." };
	if (conversation?.activities.some((a) => a.activityKind === "approval" && a.status === "pending")) {
		return { tone: "waiting", label: "Waiting for you", hint: "Claude Code asks for permission." };
	}
	const controller = conversation?.controller ?? "connecting";
	if (controller === "busy" || conversation?.turns.some((t) => t.state === "running")) return { tone: "working", label: "Working" };
	if (session.endsAt) return { tone: "idle", label: "Done", hint: `Ends ${endsAtLabel(session.endsAt)}, and its worktree is removed. A message keeps it open.` };
	if (session.doneAt) return { tone: "idle", label: "Archived", hint: "A message brings it back." };
	if (controller === "connecting") return { tone: "starting", label: "Starting" };
	if (controller === "hibernated" || controller === "stopped") {
		return { tone: "asleep", label: "Not running", hint: "A message starts the agent again and resumes the chat." };
	}
	return { tone: "idle", label: "Ready" };
}

/** The steps of the newest plan the agent reported, if it made one. */
export function latestPlan(activities: ConversationActivity[]): PlanSummary | null {
	let plan: ConversationActivity | undefined;
	for (const a of activities) if (a.activityKind === "plan" && (!plan || a.sequence > plan.sequence)) plan = a;
	const entries = (plan?.detail?.entries ?? []).map((e) => ({ content: e.content, status: e.status }));
	if (entries.length === 0) return null;
	return { entries, done: entries.filter((e) => e.status === "completed").length, total: entries.length };
}

/** A path as the reader knows it: inside the worktree, relative to it; forward slashes. */
export function displayPath(path: string, root: string | undefined): string {
	const p = path.replace(/\\/g, "/");
	if (!root) return p;
	const r = root.replace(/\\/g, "/").replace(/\/+$/, "");
	const fold = /^[a-z]:\//i.test(r) ? (s: string) => s.toLowerCase() : (s: string) => s;
	return fold(p).startsWith(`${fold(r)}/`) ? p.slice(r.length + 1) : p;
}

/**
 * The files an edit touched: the tool call's locations, or, for an agent that
 * gives none, the path in its title ("Edit src/lib.rs").
 */
export function editedPaths(activity: ConversationActivity): string[] {
	const locations = activity.detail?.locations;
	if (Array.isArray(locations) && locations.length > 0) return locations.filter((l): l is string => typeof l === "string" && l.length > 0);
	const match = /^(?:edit|write|create|delete|move|update)\s+`?([^`\s]+)`?/i.exec(activity.summary.trim());
	return match ? [match[1]] : [];
}

/** The files one tool call changed and by how much (`detail.diff`), when the agent sent its edits as diffs. */
function toolDiff(activity: ConversationActivity): DiffFile[] {
	const diff = activity.detail?.diff;
	if (!Array.isArray(diff)) return [];
	return diff.filter(
		(f): f is DiffFile =>
			typeof f === "object" &&
			f !== null &&
			typeof f.path === "string" &&
			typeof f.status === "string" &&
			typeof f.additions === "number" &&
			typeof f.deletions === "number",
	);
}

/**
 * Files edited in this chat, most recently edited first. Failed and cancelled
 * edits do not count. Where the edits carried diffs their counts add up, and a
 * file the chat created stays added however often it is edited after, as the
 * daemon sums a turn's diff.
 */
export function changedFiles(activities: ConversationActivity[], root: string | undefined): ChangedFile[] {
	const files = new Map<string, ChangedFile & { last: number }>();
	const ordered = [...activities].sort((a, b) => a.sequence - b.sequence);
	for (const a of ordered) {
		if (a.status === "failed" || a.status === "cancelled") continue;
		const diffs = new Map(toolDiff(a).map((d) => [displayPath(d.path, root), d]));
		const paths = new Set(diffs.keys());
		if (a.activityKind === "file_change") for (const raw of editedPaths(a)) paths.add(displayPath(raw, root));
		for (const path of paths) {
			const file = files.get(path) ?? { path, edits: 0, running: false, last: -1 };
			file.edits += 1;
			const diff = diffs.get(path);
			if (diff) {
				file.additions = (file.additions ?? 0) + diff.additions;
				file.deletions = (file.deletions ?? 0) + diff.deletions;
				if (!(file.status === "added" && diff.status === "modified")) file.status = diff.status;
			}
			if (a.sequence > file.last) {
				file.last = a.sequence;
				file.running = a.status === "running" || a.status === "pending";
			}
			files.set(path, file);
		}
	}
	return [...files.values()].sort((a, b) => b.last - a.last).map(({ last: _last, ...file }) => file);
}

function activityTone(a: ConversationActivity): FeedTone {
	if (a.activityKind === "approval") {
		if (a.status === "pending") return "warn";
		const chosen = a.detail?.options?.find((o) => o.id === a.detail?.decision);
		return chosen?.kind.startsWith("allow") ? "good" : "neutral";
	}
	switch (a.status) {
		case "running":
		case "pending":
			return "now";
		case "completed":
			return "good";
		case "failed":
			return "bad";
		default:
			return "neutral";
	}
}

function approvalLabel(a: ConversationActivity): string {
	if (a.status === "pending") return `Asks to: ${a.summary}`;
	const chosen = a.detail?.options?.find((o) => o.id === a.detail?.decision);
	if (a.status === "resolved" && chosen) return `${chosen.name}: ${a.summary}`;
	return `No decision: ${a.summary}`;
}

function turnEvent(turn: ConversationTurn): FeedEvent | null {
	if (!ENDED_TURN.has(turn.state) || !turn.completedAt) return null;
	const took = turn.startedAt ? ` in ${formatDuration(Date.parse(turn.completedAt) - Date.parse(turn.startedAt))}` : "";
	const label =
		turn.state === "completed"
			? `Turn finished${took}`
			: turn.state === "failed"
				? `Turn failed${turn.errorMessage ? `: ${turn.errorMessage}` : ""}`
				: turn.failureCode === "DAEMON_RESTARTED"
					? "Turn stopped when the daemon restarted"
					: "Turn stopped";
	return {
		key: `turn-${turn.id}`,
		kind: "turn",
		label,
		tone: turn.state === "completed" ? "good" : turn.state === "failed" ? "bad" : "neutral",
		at: turn.completedAt,
	};
}

/** Tool calls, permission requests and turn ends, newest first. Thinking, plans and notes stay in the chat. */
export function activityFeed(conversation: ConversationSnapshot | null, limit = 200): FeedEvent[] {
	if (!conversation) return [];
	const events: (FeedEvent & { order: number })[] = [];
	for (const a of conversation.activities) {
		if (!TOOL_KINDS.has(a.activityKind) && a.activityKind !== "approval") continue;
		events.push({
			key: a.id,
			activityId: a.id,
			kind: a.activityKind as FeedEvent["kind"],
			label: a.activityKind === "approval" ? approvalLabel(a) : a.summary,
			tone: activityTone(a),
			at: a.createdAt,
			order: a.sequence,
		});
	}
	// A turn's end sorts after everything in it, so it lands on top of its own work.
	const lastInTurn = new Map<string, number>();
	for (const item of [...conversation.activities, ...conversation.messages]) {
		if (item.turnId) lastInTurn.set(item.turnId, Math.max(lastInTurn.get(item.turnId) ?? 0, item.sequence));
	}
	for (const turn of conversation.turns) {
		const event = turnEvent(turn);
		if (event) events.push({ ...event, order: Math.max(lastInTurn.get(turn.id) ?? 0, turn.anchorSequence) + 0.5 });
	}
	return events
		.sort((a, b) => b.order - a.order)
		.slice(0, limit)
		.map(({ order: _order, ...event }) => event);
}

function latestTurn(conversation: ConversationSnapshot): TurnSummary | null {
	let turn: ConversationTurn | undefined;
	for (const t of conversation.turns) if (!turn || t.anchorSequence > turn.anchorSequence) turn = t;
	if (!turn) return null;
	const id = turn.id;
	return {
		id,
		state: turn.state,
		startedAt: turn.startedAt ?? turn.requestedAt,
		completedAt: turn.completedAt,
		tools: conversation.activities.filter((a) => a.turnId === id && TOOL_KINDS.has(a.activityKind)).length,
		running: turn.state === "running",
	};
}

export function buildInspector(session: SessionView, conversation: ConversationSnapshot | null): InspectorModel {
	const activities = conversation?.activities ?? [];
	const feed = activityFeed(conversation);
	return {
		status: chatStatus(session, conversation),
		turn: conversation ? latestTurn(conversation) : null,
		turnCount: conversation?.turns.length ?? 0,
		plan: latestPlan(activities),
		files: changedFiles(activities, session.workspacePath ?? session.workspace?.path),
		commands: activities.filter((a) => a.activityKind === "command").length,
		feed: feed.slice(0, FEED_LIMIT),
		feedTotal: feed.length,
	};
}

/** 4s, 2m 05s, 1h 12m. */
export function formatDuration(ms: number): string {
	if (!Number.isFinite(ms) || ms < 0) return "0s";
	const s = Math.floor(ms / 1000);
	if (s < 60) return `${s}s`;
	const m = Math.floor(s / 60);
	if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
	return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

/** A clock time for the feed: 14:05 today, else with the day. */
export function feedTime(iso: string, now = new Date()): string {
	const d = new Date(iso);
	if (Number.isNaN(d.getTime())) return "";
	const time = d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
	return d.toDateString() === now.toDateString() ? time : `${d.toLocaleDateString(undefined, { month: "short", day: "numeric" })} ${time}`;
}
