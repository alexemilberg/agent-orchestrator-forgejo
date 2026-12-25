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
	/** Whom it is about: a chat has one notification at a time. */
	chat: ChatToOpen;
	/** What a click opens, when not that chat: a bot's task is answered in the bot's. */
	open?: ChatToOpen;
	title: string;
	body: string;
	/** Shown without a sound: the user was told of it before. */
	silent?: boolean;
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
/** Between looks at a chat that keeps changing while it waits: each reads the whole conversation. */
const ASK_AGAIN_MS = 1_000;
/** Waits before reading a chat again after its daemon did not answer. */
const RETRY_MS = [1_000, 2_000, 5_000, 10_000, 30_000, 60_000];

const MAX_BODY = 180;

interface Watched {
	/** When the work under way began, by the daemon's clock; null while the chat rests. */
	busySince: number | null;
	/** The look scheduled or under way. */
	pending: "ask" | "end" | null;
	/** The waiting chat changed since that look was scheduled: look once more after it. */
	again: boolean;
	timer?: ReturnType<typeof setTimeout>;
	/** Bumped by every scheduled or cancelled look, so one overtaken while it reads says nothing. */
	look: number;
	/** The approvals already told about (or seen while the app was focused). */
	asked: Set<string>;
	/** The approval its notification shows. */
	shown: string | null;
}

/** Looks at a chat, dropping what it finds once `current` says no; false when the daemon did not answer. */
type Look = (current: () => boolean) => Promise<boolean>;

export class ChatNotifier {
	/** By qualified chat id. */
	private readonly chats = new Map<string, Watched>();

	constructor(private readonly deps: ChatNotifierDeps) {}

	onEvent(event: ChangeEvent): void {
		if (!event.sessionId) return;
		const target: Target = { daemonId: event.daemonId, projectId: event.projectId, id: event.sessionId };
		const key = qualify(target.daemonId, target.id);
		if (event.type === "session_created") {
			// Its setup is work too: one that fails goes straight to `exited`.
			this.watch(key).busySince ??= Date.parse(event.createdAt);
			return;
		}
		if (event.type !== "session_updated") return;
		const { activity, isTerminated } = (event.payload ?? {}) as { activity?: unknown; isTerminated?: unknown };
		if (typeof activity !== "string") return;
		if (isTerminated === true) {
			this.drop(key);
			return;
		}
		const chat = this.watch(key);

		if (activity === "idle" || activity === "exited") {
			const since = chat.busySince;
			// Already resting, or first heard of at rest: nothing ended just now.
			// (A look already scheduled still runs.)
			if (since === null) return;
			chat.busySince = null;
			this.dismiss(key, chat);
			this.schedule(chat, "end", END_DELAY_MS, (current) => this.ended(target, since, current));
			return;
		}

		chat.busySince ??= Date.parse(event.createdAt);
		if (activity === "waiting_input") {
			// Every event while it waits: a second approval can join the first, or
			// one of two be answered. Other output can keep them coming, so a look
			// already on its way is left to finish.
			if (chat.pending === "ask") chat.again = true;
			else this.schedule(chat, "ask", ASK_DELAY_MS, (current) => this.asks(target, chat, current));
		} else {
			// Working (again): what was asked is answered, what ended goes on.
			this.cancel(chat);
			this.dismiss(key, chat);
		}
	}

	/** The user has the chat (qualified id) in front of them. */
	seen(sessionId: string): void {
		this.dismiss(sessionId, this.chats.get(sessionId));
	}

	/** Forgets a daemon's chats: the app no longer connects to it, or its id now names another server. */
	removeDaemon(daemonId: string): void {
		for (const key of [...this.chats.keys()]) {
			if (key.startsWith(qualify(daemonId, ""))) this.drop(key);
		}
	}

	private watch(key: string): Watched {
		let chat = this.chats.get(key);
		if (!chat) {
			chat = { busySince: null, pending: null, again: false, look: 0, asked: new Set(), shown: null };
			this.chats.set(key, chat);
		}
		return chat;
	}

	private dismiss(key: string, chat: Watched | undefined): void {
		if (chat) chat.shown = null;
		this.deps.dismiss(key);
	}

	private drop(key: string): void {
		const chat = this.chats.get(key);
		if (chat) this.cancel(chat);
		this.chats.delete(key);
		this.deps.dismiss(key);
	}

	private cancel(chat: Watched): void {
		clearTimeout(chat.timer);
		chat.pending = null;
		chat.again = false;
		chat.look++;
	}

	private schedule(chat: Watched, kind: "ask" | "end", delay: number, look: Look, attempt = 0): void {
		this.cancel(chat);
		chat.pending = kind;
		const mine = chat.look;
		const current = () => chat.look === mine;
		chat.timer = setTimeout(() => {
			void look(current)
				.catch((error: unknown) => {
					console.error("[notifications] could not read the chat", error);
					return false;
				})
				.then((answered) => {
					if (!current()) return;
					const retry = RETRY_MS[attempt];
					if (!answered && retry !== undefined) this.schedule(chat, kind, retry, look, attempt + 1);
					else if (chat.again) this.schedule(chat, kind, ASK_AGAIN_MS, look);
					else chat.pending = null;
				});
		}, delay);
	}

	private async read(target: Target): Promise<{ session: SessionView; conversation: ConversationSnapshot } | null> {
		const path = `/api/v1/sessions/${encodeURIComponent(target.id)}`;
		const [view, conversation] = await Promise.all([this.deps.get(target.daemonId, path), this.deps.get(target.daemonId, `${path}/conversation`)]);
		const session = (view as { session?: SessionView } | null)?.session;
		return session && conversation ? { session, conversation: conversation as ConversationSnapshot } : null;
	}

	private async asks(target: Target, chat: Watched, current: () => boolean): Promise<boolean> {
		const read = await this.read(target);
		if (!current()) return true;
		if (!read) return false;
		const pending = read.conversation.activities.filter((a) => a.activityKind === "approval" && a.status === "pending");
		const fresh = pending.filter((a) => !chat.asked.has(a.id));
		for (const approval of fresh) chat.asked.add(approval.id);
		const answered = chat.shown !== null && !pending.some((a) => a.id === chat.shown);
		if (fresh.length === 0 && !answered) return true;
		// A new one, or the one still open once the one shown was answered.
		const next = fresh.at(-1) ?? pending.at(-1);
		if (next && this.deps.settings().needsInput && !this.deps.focused()) {
			chat.shown = next.id;
			const question = next.detail?.questions?.[0]?.question;
			this.show(target, read.session, question ? `Asks: ${question}` : `Needs your approval: ${next.summary}`, fresh.length === 0);
		} else if (answered) {
			this.dismiss(qualify(target.daemonId, target.id), chat);
		}
		return true;
	}

	private async ended(target: Target, since: number, current: () => boolean): Promise<boolean> {
		if (!this.deps.settings().finished || this.deps.focused()) return true;
		const read = await this.read(target);
		if (!current() || this.deps.focused()) return true;
		if (!read) return false;
		const { session, conversation } = read;
		// A bot's task: the bot itself tells the user what came of it.
		if (session.workspace?.kind === "bot_task") return true;
		// The user is already done with it.
		if (session.isTerminated || session.doneAt || session.endsAt) return true;
		// Only a turn that ended in this stretch of work: an agent that merely
		// (re)started, or one that stopped while idle, finished nothing.
		const turn = conversation.turns.filter((t) => t.completedAt && Date.parse(t.completedAt) >= since).at(-1);
		if (turn?.state === "failed" || (turn?.state === "interrupted" && turn.failureCode === "DAEMON_RESTARTED")) {
			this.show(target, session, `Failed: ${turn.errorMessage || "The agent stopped."}`);
		} else if (turn?.state === "completed") {
			const reply = conversation.messages.filter((m) => m.role === "assistant" && m.turnId === turn.id && m.text.trim()).at(-1);
			// A bot writes to the user, as people do; a chat reports on its work.
			const isBot = session.workspace?.kind === "bot";
			if (reply) this.show(target, session, isBot ? plainText(reply.text) : `Finished: ${plainText(reply.text)}`);
			else if (!isBot) this.show(target, session, "Finished");
		}
		// Otherwise interrupted or cancelled: the user did that.
		return true;
	}

	private show(target: Target, session: SessionView, body: string, silent = false): void {
		const { botId } = session.workspace ?? {};
		this.deps.show({
			...(botId ? { open: { sessionId: qualify(target.daemonId, botId), projectId: "" } } : {}),
			chat: { sessionId: qualify(target.daemonId, target.id), projectId: target.projectId ? qualify(target.daemonId, target.projectId) : "" },
			title: oneLine(session.displayName) || "Chat",
			body: oneLine(body),
			...(silent ? { silent } : {}),
		});
	}
}

/** The daemon's own ids of a chat. */
interface Target {
	daemonId: string;
	projectId: string;
	id: string;
}

/** One short line, otherwise as written: a command or path must read as it is. */
export function oneLine(text: string): string {
	const line = text.replace(/\s+/g, " ").trim();
	const chars = [...line];
	return chars.length > MAX_BODY ? `${chars.slice(0, MAX_BODY - 1).join("").trimEnd()}…` : line;
}

/** Markdown as one short plain line: a notification renders none of it. */
export function plainText(markdown: string): string {
	return oneLine(
		markdown
			.replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
			.replace(/^\s*(?:#{1,6}|>|[-*+])\s+/gm, "")
			.replace(/\*\*|__|`+/g, ""),
	);
}
