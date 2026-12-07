// Records how the Rust daemon's database changes through one chat's life.
//
// Starts the real `aors` with `fake-acp-agent` in a throwaway home, drives the
// HTTP API through a scripted scenario, and copies every table after each
// step. While a step runs it also copies the tables each time a new
// change_log row commits, so the writes between two steps can be replayed.

import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const TOKEN = "db-flow-0123456789abcdef0123456789abcdef";
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** The scenario's step ids, in order. template.html explains each one. */
export const STEP_IDS = [
	"start", "add-project", "first-turn", "needs-approval", "approved", "settings",
	"streaming", "interrupted", "stopped", "restarted", "resumed", "ended",
];

/**
 * Runs the scenario. `bin` is the cargo output folder holding `aors` and
 * `fake-acp-agent`. Returns `{ base, steps }`: the throwaway folder (removed
 * afterwards unless `keep`) and one entry per step.
 */
export async function record({ bin, keep = false, log = () => {} }) {
	// node:sqlite prints an ExperimentalWarning on some Node versions; it is noise here.
	const { DatabaseSync } = await import("node:sqlite");
	const exe = process.platform === "win32" ? ".exe" : "";
	const aors = join(bin, `aors${exe}`);
	const fake = join(bin, `fake-acp-agent${exe}`);
	const base = mkdtempSync(join(tmpdir(), "aors-db-flow-"));
	const home = join(base, "home");
	const repo = join(base, "my-app");
	const dbPath = join(home, "data", "aors.db");

	mkdirSync(repo);
	const git = (...args) => execFileSync("git", ["-C", repo, "-c", "user.email=me@example.com", "-c", "user.name=Me", ...args], { stdio: "pipe" });
	git("init", "-q", "-b", "main");
	writeFileSync(join(repo, "README.md"), "# my-app\n");
	git("add", ".");
	git("commit", "-q", "-m", "initial commit");

	let daemon;
	let port;
	const start = () =>
		new Promise((resolve, reject) => {
			daemon = spawn(aors, ["serve", "--port", "0", "--exit-on-stdin-close"], {
				env: { ...process.env, AORS_HOME: home, AORS_TOKEN: TOKEN, AORS_CLAUDE_ACP_COMMAND: fake, RUST_LOG: "warn" },
				stdio: ["pipe", "pipe", "pipe"],
			});
			let out = "";
			let err = "";
			daemon.stdout.on("data", (chunk) => {
				out += chunk;
				const line = out.split("\n").find((l) => l.includes('"ready"'));
				if (line && !port) {
					port = JSON.parse(line).port;
					resolve();
				}
			});
			daemon.stderr.on("data", (chunk) => (err += chunk));
			daemon.on("exit", (code) => {
				if (!port) reject(new Error(`aors exited with ${code} before it was ready:\n${err}`));
			});
		});
	// Closing stdin stops it as the desktop app does on quit.
	const stop = () =>
		new Promise((resolve) => {
			daemon.on("exit", resolve);
			daemon.stdin.end();
			port = undefined;
		});

	const api = async (method, path, body) => {
		const res = await fetch(`http://127.0.0.1:${port}/api/v1${path}`, {
			method,
			headers: { Authorization: `Bearer ${TOKEN}`, ...(body ? { "Content-Type": "application/json" } : {}) },
			body: body ? JSON.stringify(body) : undefined,
		});
		const text = await res.text();
		const result = { method, path, body, status: res.status, response: text ? JSON.parse(text) : null };
		if (res.status >= 400) throw new Error(`${method} ${path} answered ${res.status}: ${text}`);
		return result;
	};
	const conversation = async (sid) => (await api("GET", `/sessions/${sid}/conversation`)).response;
	const waitFor = async (sid, what, done) => {
		for (let i = 0; i < 250; i++) {
			const c = await conversation(sid);
			if (done(c)) return c;
			await sleep(40);
		}
		throw new Error(`timed out waiting for ${what}`);
	};
	const turnsDone = (c, n) => c.turns.length === n && c.turns.every((t) => t.state !== "queued" && t.state !== "running");

	const dump = () => {
		const db = new DatabaseSync(dbPath, { readOnly: true });
		try {
			const version = db.prepare("PRAGMA user_version").get().user_version;
			const names = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY rowid").all().map((r) => r.name);
			const tables = {};
			for (const name of names) {
				const columns = db.prepare(`PRAGMA table_info(${name})`).all().map((c) => c.name);
				tables[name] = { columns, rows: db.prepare(`SELECT * FROM ${name} ORDER BY rowid`).all() };
			}
			return { version, tables };
		} finally {
			db.close();
		}
	};
	const maxSeq = (fallback) => {
		try {
			const db = new DatabaseSync(dbPath, { readOnly: true });
			try {
				return db.prepare("SELECT COALESCE(MAX(seq), 0) AS s FROM change_log").get().s;
			} finally {
				db.close();
			}
		} catch {
			return fallback; // the database is between daemons
		}
	};

	const steps = [];
	let micro = [];
	let lastSeq = 0;
	let watcher;
	const watch = () => {
		watcher = setInterval(() => {
			const seq = maxSeq(lastSeq);
			if (seq > lastSeq) {
				lastSeq = seq;
				micro.push({ seq, ...dump() });
			}
		}, 1);
	};
	const step = async (id, calls) => {
		await sleep(250); // let the daemon's 100 ms flush land
		const end = dump();
		steps.push({ id, calls, micro, ...end });
		log(`recorded ${id} (${micro.length} intermediate)`);
		micro = [];
		lastSeq = Math.max(lastSeq, ...end.tables.change_log.rows.map((r) => r.seq), 0);
	};

	try {
		await start();
		await step("start", []);
		watch();

		const added = await api("POST", "/projects", { path: repo });
		const pid = added.response.project.id;
		await step("add-project", [added]);

		const created = await api("POST", "/sessions", { projectId: pid, prompt: "hello there" });
		const sid = created.response.session.id;
		await waitFor(sid, "the first turn", (c) => turnsDone(c, 1) && c.usage);
		await step("first-turn", [created]);

		const asked = await api("POST", `/sessions/${sid}/conversation/messages`, { text: "permission please", clientMessageId: "c-2" });
		const pending = await waitFor(sid, "the approval", (c) => c.activities.some((a) => a.activityKind === "approval" && a.status === "pending"));
		await step("needs-approval", [asked]);

		const requestId = pending.activities.find((a) => a.activityKind === "approval").requestId;
		const resolved = await api("POST", `/sessions/${sid}/conversation/approvals/${requestId}/resolve`, { decisionId: "allow" });
		await waitFor(sid, "the second turn", (c) => turnsDone(c, 2));
		await step("approved", [resolved]);

		const settings = await api("PATCH", `/sessions/${sid}/conversation/settings`, { model: "haiku", approvalMode: "accept-edits" });
		await step("settings", [settings]);

		const slow = await api("POST", `/sessions/${sid}/conversation/messages`, { text: "go slow", clientMessageId: "c-3" });
		await waitFor(sid, "streaming", (c) => c.messages.some((m) => m.streaming && m.text.includes("tick tick")));
		await step("streaming", [slow]);

		const interrupted = await api("POST", `/sessions/${sid}/conversation/interrupt`);
		await waitFor(sid, "the interrupt", (c) => turnsDone(c, 3));
		await step("interrupted", [interrupted]);

		await stop();
		await step("stopped", []);
		await start();
		await step("restarted", []);

		const back = await api("POST", `/sessions/${sid}/conversation/messages`, { text: "are you back?", clientMessageId: "c-4" });
		await waitFor(sid, "the resumed turn", (c) => turnsDone(c, 4));
		await step("resumed", [back]);

		const ended = await api("DELETE", `/sessions/${sid}`);
		await step("ended", [ended]);
	} finally {
		clearInterval(watcher);
		if (port) await stop();
	}
	if (!keep) rmSync(base, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
	return { base, steps };
}
