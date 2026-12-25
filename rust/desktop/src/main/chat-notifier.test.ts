import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ChangeEvent } from "../shared/bridge";
import { ChatNotifier, oneLine, plainText, type ChatNotice } from "./chat-notifier";

const START = Date.parse("2026-01-01T10:00:00Z");
const at = (ms: number) => new Date(START + ms).toISOString();

function setup() {
	const state = {
		focused: false,
		settings: { needsInput: true, finished: true },
		session: { displayName: "Fix login", isTerminated: false } as Record<string, unknown>,
		turns: [] as unknown[],
		messages: [] as unknown[],
		activities: [] as unknown[],
	};
	const shown: ChatNotice[] = [];
	const dismissed: string[] = [];
	const get = vi.fn(async (_daemon: string, path: string): Promise<unknown> =>
		path.endsWith("/conversation") ? { turns: state.turns, messages: state.messages, activities: state.activities } : { session: state.session },
	);
	const notifier = new ChatNotifier({
		settings: () => state.settings,
		focused: () => state.focused,
		get,
		show: (notice) => shown.push(notice),
		dismiss: (id) => dismissed.push(id),
	});
	let seq = 0;
	const send = (activity: string, ms: number, extra: Partial<ChangeEvent> = {}, isTerminated = false) =>
		notifier.onEvent({ daemonId: "local", seq: ++seq, projectId: "orc", sessionId: "orc-1", type: "session_updated", payload: { activity, isTerminated }, createdAt: at(ms), ...extra });
	return { state, shown, dismissed, get, notifier, send };
}

const settle = () => vi.advanceTimersByTimeAsync(2_000);
const turn = (state: string, ms: number, extra = {}) => ({ id: "t1", state, completedAt: at(ms), ...extra });
const approval = (id: string, summary: string, extra = {}) => ({ id, activityKind: "approval", status: "pending", summary, ...extra });

describe("ChatNotifier", () => {
	beforeEach(() => void vi.useFakeTimers());
	afterEach(() => void vi.useRealTimers());

	it("tells that a turn finished, with the reply", async () => {
		const t = setup();
		t.send("active", 0);
		t.state.turns = [turn("completed", 5_000)];
		t.state.messages = [
			{ role: "user", turnId: "t1", text: "go" },
			{ role: "assistant", turnId: "t1", text: "**Done.**\n\nAll tests pass." },
		];
		t.send("idle", 5_000);
		await settle();
		expect(t.shown).toEqual([{ chat: { projectId: "local:orc", sessionId: "local:orc-1" }, title: "Fix login", body: "Finished: Done. All tests pass." }]);
	});

	it("gives a bot's reply as it is, and leaves its tasks to the bot", async () => {
		const reply = async (kind: string) => {
			const t = setup();
			t.state.session = { displayName: "Scout", isTerminated: false, workspace: { kind } };
			t.send("active", 0);
			t.state.turns = [turn("completed", 5_000)];
			t.state.messages = [{ role: "assistant", turnId: "t1", text: "Take the second one." }];
			t.send("idle", 5_000);
			await settle();
			return t.shown.map((n) => [n.title, n.body]);
		};
		expect(await reply("bot")).toEqual([["Scout", "Take the second one."]]);
		expect(await reply("bot_task")).toEqual([]);
	});

	it("tells what a bot's task asks, and opens the bot", async () => {
		const t = setup();
		t.state.session = { displayName: "Compare prices", workspace: { kind: "bot_task", state: "ready", botId: "bot-1" } };
		t.state.activities = [approval("a", "Create an issue")];
		t.send("waiting_input", 0, { sessionId: "task-2", projectId: "" });
		await settle();
		expect(t.shown).toEqual([
			{
				chat: { projectId: "", sessionId: "local:task-2" },
				open: { projectId: "", sessionId: "local:bot-1" },
				title: "Compare prices",
				body: "Needs your approval: Create an issue",
			},
		]);
	});

	it("tells why a turn failed, also when the agent exited", async () => {
		const t = setup();
		t.send("active", 0);
		t.state.turns = [turn("failed", 100, { errorMessage: "The agent stopped: code 1." })];
		t.send("exited", 100);
		await settle();
		expect(t.shown.map((n) => n.body)).toEqual(["Failed: The agent stopped: code 1."]);
	});

	it("waits for the last queued turn", async () => {
		const t = setup();
		t.send("active", 0);
		t.state.turns = [turn("completed", 100)];
		t.send("idle", 100);
		t.send("active", 101);
		await settle();
		expect(t.shown).toEqual([]);
		t.state.turns = [turn("completed", 100), turn("completed", 9_000, { id: "t2" })];
		t.send("idle", 9_000);
		await settle();
		expect(t.shown).toHaveLength(1);
	});

	it("says nothing when an agent only starts, or a turn was interrupted", async () => {
		const t = setup();
		t.state.turns = [turn("completed", -60_000)];
		t.send("starting", 0);
		t.send("idle", 500);
		await settle();
		t.send("active", 5_000);
		t.state.turns = [turn("interrupted", 6_000)];
		t.send("idle", 6_000);
		await settle();
		expect(t.shown).toEqual([]);
	});

	it("still tells when the resting chat changes again before the look", async () => {
		const t = setup();
		t.send("active", 0);
		t.state.turns = [turn("completed", 100)];
		t.send("idle", 100);
		// Its title arrives.
		t.send("idle", 200);
		await settle();
		expect(t.shown).toHaveLength(1);
	});

	it("tells about each approval once, and takes it back once answered", async () => {
		const t = setup();
		t.send("active", 0);
		t.state.activities = [approval("a1", "npm install")];
		t.send("waiting_input", 100);
		await settle();
		t.send("waiting_input", 200);
		await settle();
		expect(t.shown.map((n) => n.body)).toEqual(["Needs your approval: npm install"]);
		t.state.activities = [approval("a1", "npm install"), approval("a2", "git push")];
		t.send("waiting_input", 300);
		await settle();
		expect(t.shown.at(-1)?.body).toBe("Needs your approval: git push");
		t.dismissed.length = 0;
		t.send("active", 400);
		expect(t.dismissed).toEqual(["local:orc-1"]);
	});

	it("shows the question the agent asks", async () => {
		const t = setup();
		t.state.activities = [approval("a1", "AskUserQuestion", { detail: { questions: [{ question: "Which database?", options: [] }] } })];
		t.send("waiting_input", 0);
		await settle();
		expect(t.shown.map((n) => n.body)).toEqual(["Asks: Which database?"]);
	});

	it("stays quiet while the app is focused, also later about the same approval", async () => {
		const t = setup();
		t.state.focused = true;
		t.state.activities = [approval("a1", "npm install")];
		t.send("waiting_input", 0);
		await settle();
		t.state.focused = false;
		t.send("waiting_input", 100);
		await settle();
		t.state.focused = true;
		t.state.turns = [turn("completed", 200)];
		t.send("idle", 200);
		await settle();
		expect(t.shown).toEqual([]);
	});

	it("follows the settings", async () => {
		const t = setup();
		t.state.settings = { needsInput: false, finished: false };
		t.state.activities = [approval("a1", "npm install")];
		t.send("waiting_input", 0);
		await settle();
		t.state.turns = [turn("completed", 200)];
		t.send("idle", 200);
		await settle();
		expect(t.shown).toEqual([]);
	});

	it("says nothing about a chat ended, marked done or on a removed daemon", async () => {
		const t = setup();
		t.state.turns = [turn("completed", 100)];
		t.send("active", 0);
		t.send("exited", 100, {}, true);
		await settle();
		t.state.session = { displayName: "x", isTerminated: false, endsAt: at(0) };
		t.send("active", 0);
		t.send("idle", 100);
		await settle();
		t.state.session = { displayName: "x", isTerminated: false };
		t.send("active", 0);
		t.send("idle", 100);
		t.notifier.removeDaemon("local");
		await settle();
		expect(t.shown).toEqual([]);
	});

	it("drops a look overtaken while it reads", async () => {
		const t = setup();
		t.send("active", 0);
		t.state.turns = [turn("completed", 100)];
		t.get.mockImplementation(async (_d, path) => {
			await new Promise((resolve) => setTimeout(resolve, 500));
			return path.endsWith("/conversation") ? { turns: t.state.turns, messages: [], activities: [] } : { session: t.state.session };
		});
		t.send("idle", 100);
		await vi.advanceTimersByTimeAsync(1_100);
		t.send("active", 1_100);
		await settle();
		expect(t.shown).toEqual([]);
	});

	it("tells about an approval while other output keeps coming", async () => {
		const t = setup();
		t.state.activities = [approval("a1", "npm install")];
		for (let ms = 0; ms < 3_000; ms += 100) {
			t.send("waiting_input", ms);
			await vi.advanceTimersByTimeAsync(100);
		}
		expect(t.shown).toHaveLength(1);
		// Paced: not a read per event (two requests a look).
		expect(t.get.mock.calls.length).toBeLessThanOrEqual(8);
	});

	it("sees an approval that joined while it was reading", async () => {
		const t = setup();
		t.state.activities = [approval("a1", "npm install")];
		t.send("waiting_input", 0);
		t.get.mockImplementationOnce(async () => {
			t.state.activities = [approval("a1", "npm install"), approval("a2", "git push")];
			t.send("waiting_input", 300);
			return { session: t.state.session };
		});
		await settle();
		expect(t.shown.at(-1)?.body).toBe("Needs your approval: git push");
	});

	it("tells about a new chat whose setup failed", async () => {
		const t = setup();
		t.send("", 0, { type: "session_created", payload: {} });
		t.state.turns = [turn("failed", 100, { errorMessage: "Could not create the worktree." })];
		t.send("exited", 100);
		await settle();
		expect(t.shown.map((n) => n.body)).toEqual(["Failed: Could not create the worktree."]);
	});

	it("tells about work cut off by a daemon restart", async () => {
		const t = setup();
		t.send("active", 0);
		t.state.turns = [turn("interrupted", 100, { failureCode: "DAEMON_RESTARTED", errorMessage: "The daemon stopped during this turn." })];
		t.send("idle", 100);
		await settle();
		expect(t.shown.map((n) => n.body)).toEqual(["Failed: The daemon stopped during this turn."]);
	});

	it("reads again when the daemon did not answer, and gives up in the end", async () => {
		const t = setup();
		t.state.activities = [approval("a1", "npm install")];
		t.get.mockResolvedValueOnce(null);
		t.send("waiting_input", 0);
		await settle();
		expect(t.shown).toHaveLength(1);

		t.send("active", 3_000);
		t.get.mockResolvedValue(null);
		t.send("idle", 4_000);
		await vi.advanceTimersByTimeAsync(600_000);
		const calls = t.get.mock.calls.length;
		await vi.advanceTimersByTimeAsync(600_000);
		expect(t.get.mock.calls.length).toBe(calls);
		expect(t.shown).toHaveLength(1);
	});

	it("moves on to the approval still open once the one shown is answered", async () => {
		const t = setup();
		t.state.activities = [approval("a1", "npm install"), approval("a2", "git push")];
		t.send("waiting_input", 0);
		await settle();
		t.state.activities = [approval("a1", "npm install"), approval("a2", "git push", { status: "resolved" })];
		t.send("waiting_input", 3_000);
		await settle();
		expect(t.shown.map((n) => [n.body, n.silent ?? false])).toEqual([
			["Needs your approval: git push", false],
			["Needs your approval: npm install", true],
		]);
		// Seen by the user: later changes do not bring it back.
		t.notifier.seen("local:orc-1");
		t.send("waiting_input", 6_000);
		await settle();
		expect(t.shown).toHaveLength(2);
	});

	it("shows commands as they are, and a reply without its markdown", async () => {
		const t = setup();
		t.state.activities = [approval("a1", "rm -rf src/__pycache__ src/**/*.pyc")];
		t.send("waiting_input", 0);
		await settle();
		t.state.turns = [turn("completed", 100)];
		t.state.messages = [{ role: "assistant", turnId: "t1", text: "## Summary\n\nAll tests pass." }];
		t.send("idle", 100);
		await settle();
		expect(t.shown.map((n) => n.body)).toEqual(["Needs your approval: rm -rf src/__pycache__ src/**/*.pyc", "Finished: Summary All tests pass."]);
	});

	it("names a plain chat without a project, and one without a title", async () => {
		const t = setup();
		t.state.session = { displayName: " ", isTerminated: false };
		t.send("active", 0, { projectId: "" });
		t.state.turns = [turn("completed", 100)];
		t.send("idle", 100, { projectId: "" });
		await settle();
		expect(t.shown).toEqual([{ chat: { projectId: "", sessionId: "local:orc-1" }, title: "Chat", body: "Finished" }]);
	});
});

describe("oneLine", () => {
	it("folds whitespace and cuts, nothing else", () => {
		expect(oneLine(" a\n\tb __c__ ")).toBe("a b __c__");
		expect([...oneLine("é".repeat(500))]).toHaveLength(180);
	});
});

describe("plainText", () => {
	it("drops markdown and folds to one short line", () => {
		expect(plainText("# Title\n\n- see [the docs](https://x.y) and `snake_case`")).toBe("Title see the docs and snake_case");
		expect([...plainText("é".repeat(500))]).toHaveLength(180);
	});
});
