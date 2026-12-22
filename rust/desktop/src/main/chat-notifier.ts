// Decides when a chat is worth a desktop notification: it asks for an
// approval or an answer, or its work ended. It follows the daemons' change
// streams, so it covers every chat on every connected daemon whether or not a
// window shows it.
//
// An event says only what the chat's agent is doing now (`activity`), and a
// change can be over in a moment (a queued message starts the next turn right
// after the last one). So a change is looked at again shortly after, in the
// chat's conversation, which also has the words to show.

import type { ChangeEvent, ConversationSnapshot, SessionView } from "../shared/bridge";
import { qualify } from "../shared/daemon-ids";
import type { ChatToOpen, NotificationSettings } from "../shared/notifications";

export interface ChatNotice {
	chat: ChatToOpen;
	title: string;
	body: string;
}

export interface ChatNotifierDeps {
	settings: () => NotificationSettings;
	/** Whether the user is looking at the app: then nothing is shown. */
	focused: () => boolean;
	/** `GET path` on a daemon; null when it did not answer with a body. */
	get: (daemonId: string, path: string) => Promise<unknown>;
	/** Shows a chat's notification in place of its last one. */
	show: (notice: ChatNotice) => void;
	/** Takes back a chat's notification: it no longer holds. */
	dismiss: (sessionId: string) => void;
}

/** Long enough for an approval answered at once, or a next queued turn, to show up first. */
export const ASK_DELAY_MS = 300;
export const END_DELAY_MS = 1_000;

const MAX_BODY = 180;

interface Watched {
	/** When the work under way began, by the daemon's clock; null while the chat rests. */
	busySince: number | null;
	timer?: ReturnType<typeof setTimeout>;
	/** Bumped by every scheduled or cancelled look, so one overtaken while it reads says nothing. */
	look: number;
	/** The approvals already told about (or seen while the app was focused). */
	asked: Set<string>;
}

export class ChatNotifier {
	/** By qualified chat id. */
	private readonly chats = new Map<string, Watched>();

	constructor(private readonly deps: ChatNotifierDeps) {}

	onEvent(event: ChangeEvent): void {
		if (event.type !== "session_updated" || !event.sessionId) return;
		const { activity, isTerminated } = (event.payload ?? {}) as { activity?: unknown; isTerminated?: unknown };
		if (typeof activity !== "string") return;
		const target: Target = { daemonId: event.daemonId, projectId: event.projectId, id: event.sessionId };
		const key = qualify(target.daemonId, target.id);
		if (isTerminated === true) {
			this.drop(key);
			return;
		}
		let chat = this.chats.get(key);
		if (!chat) {
			chat = { busySince: null, look: 0, asked: new Set() };
			this.chats.set(key, chat);
		}

		if (activity === "idle" || activity === "exited") {
			const since = chat.busySince;
			// Already resting, or first heard of at rest: nothing ended just now.
			// (A look already scheduled still runs.)
			if (since === null) return;
			chat.busySince = null;
			this.deps.dismiss(key);
			this.schedule(chat, END_DELAY_MS, (current) => this.ended(target, since, current));
			return;
		}

		chat.busySince ??= Date.parse(event.createdAt);
		if (activity === "waiting_input") {
			// Every event while it waits: a second approval can join the first.
			this.schedule(chat, ASK_DELAY_MS, (current) => this.asks(target, chat, current));
		} else {
			// Working (again): what was asked is answered, what ended goes on.
			this.cancel(chat);
			this.deps.dismiss(key);
		}
	}

	/** A daemon the app no longer connects to. */
	removeDaemon(daemonId: string): void {
		for (const key of [...this.chats.keys()]) {
			if (key.startsWith(qualify(daemonId, ""))) this.drop(key);
		}
	}

	private drop(key: string): void {
		const chat = this.chats.get(key);
		if (chat) this.cancel(chat);
		this.chats.delete(key);
		this.deps.dismiss(key);
	}

	private cancel(chat: Watched): void {
		clearTimeout(chat.timer);
		chat.look++;
	}

	private schedule(chat: Watched, delay: number, look: (current: () => boolean) => Promise<void>): void {
		this.cancel(chat);
		const mine = chat.look;
		chat.timer = setTimeout(() => {
			look(() => chat.look === mine).catch((error: unknown) => console.error("[notifications] could not read the chat", error));
		}, delay);
	}

	private async read(target: Target): Promise<{ session: SessionView; conversation: ConversationSnapshot } | null> {
		const path = `/api/v1/sessions/${encodeURIComponent(target.id)}`;
		const [view, conversation] = await Promise.all([this.deps.get(target.daemonId, path), this.deps.get(target.daemonId, `${path}/conversation`)]);
		const session = (view as { session?: SessionView } | null)?.session;
		return session && conversation ? { session, conversation: conversation as ConversationSnapshot } : null;
	}

	private async asks(target: Target, chat: Watched, current: () => boolean): Promise<void> {
		const read = await this.read(target);
		if (!read || !current()) return;
		const pending = read.conversation.activities.filter((a) => a.activityKind === "approval" && a.status === "pending" && !chat.asked.has(a.id));
		const latest = pending.at(-1);
		if (!latest) return;
		for (const approval of pending) chat.asked.add(approval.id);
		if (!this.deps.settings().needsInput || this.deps.focused()) return;
		const question = latest.detail?.questions?.[0]?.question;
		this.show(target, read.session, question ? `Asks: ${question}` : `Needs your approval: ${latest.summary}`);
	}

	private async ended(target: Target, since: number, current: () => boolean): Promise<void> {
		if (!this.deps.settings().finished || this.deps.focused()) return;
		const read = await this.read(target);
		if (!read || !current() || this.deps.focused()) return;
		const { session, conversation } = read;
		// The user is already done with it.
		if (session.isTerminated || session.doneAt || session.endsAt) return;
		// Only a turn that ended in this stretch of work: an agent that merely
		// (re)started, or one that stopped while idle, finished nothing.
		const turn = conversation.turns.filter((t) => t.completedAt && Date.parse(t.completedAt) >= since).at(-1);
		if (turn?.state === "failed") {
			this.show(target, session, `Failed: ${turn.errorMessage || "The agent stopped."}`);
		} else if (turn?.state === "completed") {
			const reply = conversation.messages.filter((m) => m.role === "assistant" && m.turnId === turn.id && m.text.trim()).at(-1);
			this.show(target, session, reply ? `Finished: ${reply.text}` : "Finished");
		}
		// Interrupted or cancelled: the user did that.
	}

	private show(target: Target, session: SessionView, body: string): void {
		this.deps.show({
			chat: { sessionId: qualify(target.daemonId, target.id), projectId: target.projectId ? qualify(target.daemonId, target.projectId) : "" },
			title: plainText(session.displayName) || "Chat",
			body: plainText(body),
		});
	}
}

/** The daemon's own ids of a chat. */
interface Target {
	daemonId: string;
	projectId: string;
	id: string;
}

/** Markdown as one short plain line: a notification renders none of it. */
export function plainText(text: string): string {
	const line = text
		.replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
		.replace(/^\s*(?:#{1,6}|>|[-*+])\s+/gm, "")
		.replace(/\*\*|__|`+/g, "")
		.replace(/\s+/g, " ")
		.trim();
	const chars = [...line];
	return chars.length > MAX_BODY ? `${chars.slice(0, MAX_BODY - 1).join("").trimEnd()}…` : line;
}
