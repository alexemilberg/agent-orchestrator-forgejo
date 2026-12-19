import { describe, expect, it } from "vitest";
import {
	connectionsView,
	parseConnectionFile,
	planDaemons,
	removeServer,
	savedToken,
	saveServer,
	setLocal,
	setServerEnabled,
	type ConnectionFile,
	type TokenCrypto,
} from "./connection-settings";

/** Reversible stand-in for safeStorage. */
const crypto: TokenCrypto = {
	available: () => true,
	encrypt: (t) => Buffer.from(`enc:${t}`).toString("base64"),
	decrypt: (s) => {
		const t = Buffer.from(s, "base64").toString();
		if (!t.startsWith("enc:")) throw new Error("bad");
		return t.slice(4);
	},
};
const noCrypto: TokenCrypto = { available: () => false, encrypt: () => { throw new Error("no"); }, decrypt: () => { throw new Error("no"); } };
let ids = 0;
const newId = () => `s${++ids}`;

function saved(file: ConnectionFile, input: { id?: string; url: string; token?: string }, c = crypto): ConnectionFile {
	const res = saveServer(file, input, c, newId);
	if ("error" in res) throw new Error(res.error);
	return res.file;
}

describe("connection settings", () => {
	it("reads a missing or broken file as this computer's daemon only", () => {
		expect(parseConnectionFile(null)).toEqual({ local: true, servers: [] });
		expect(parseConnectionFile("{nope")).toEqual({ local: true, servers: [] });
		expect(parseConnectionFile("42")).toEqual({ local: true, servers: [] });
		expect(planDaemons(parseConnectionFile(null), {}, crypto)).toEqual({ daemons: [{ id: "local", kind: "local" }], fromEnv: false });
	});

	it("reads a file from before several daemons as the one daemon it chose", () => {
		const servers = [
			{ id: "a", url: "http://a:3301", token: crypto.encrypt("ta") },
			{ id: "b", url: "http://b:3301", token: crypto.encrypt("tb") },
		];
		const remote = parseConnectionFile(JSON.stringify({ active: "b", servers }));
		expect(remote.local).toBe(false);
		expect(remote.servers.map((s) => [s.id, s.enabled])).toEqual([
			["a", false],
			["b", true],
		]);
		expect(planDaemons(remote, {}, crypto).daemons).toEqual([{ id: "b", kind: "remote", url: "http://b:3301", token: "tb" }]);

		const local = parseConnectionFile(JSON.stringify({ active: "local", servers }));
		expect(local.local).toBe(true);
		expect(local.servers.every((s) => !s.enabled)).toBe(true);
		// An active server that is not saved means this computer.
		expect(parseConnectionFile(JSON.stringify({ active: "gone", servers: [] })).local).toBe(true);
	});

	it("drops malformed and duplicate servers, and ones that take a reserved id", () => {
		const file = parseConnectionFile(
			JSON.stringify({
				local: false,
				servers: [
					{ id: "a", url: "http://a", token: "x", enabled: true },
					{ id: "a", url: "http://dup", token: "x", enabled: true },
					{ id: "local", url: "http://l", token: "x", enabled: true },
					{ id: "env", url: "http://e", token: "x", enabled: true },
					{ id: "c", url: 3 },
				],
			}),
		);
		expect(file.servers.map((s) => s.url)).toEqual(["http://a"]);
	});

	it("connects to this computer and every switched-on server, in order", () => {
		let file = saved(parseConnectionFile(null), { url: "http://srv:3301", token: " orc_abc " });
		file = saved(file, { url: "http://box:3301", token: "orc_box" });
		expect(JSON.stringify(file)).not.toContain("orc_abc");
		const round = parseConnectionFile(JSON.stringify(file));
		const [srv, box] = round.servers;
		expect(planDaemons(round, {}, crypto).daemons).toEqual([
			{ id: "local", kind: "local" },
			{ id: srv.id, kind: "remote", url: "http://srv:3301", token: "orc_abc" },
			{ id: box.id, kind: "remote", url: "http://box:3301", token: "orc_box" },
		]);

		const off = setLocal(setServerEnabled(round, srv.id, false)!, false);
		expect(planDaemons(off, {}, crypto).daemons).toEqual([{ id: box.id, kind: "remote", url: "http://box:3301", token: "orc_box" }]);
		expect(connectionsView(off, planDaemons(off, {}, crypto))).toEqual({
			local: false,
			servers: [
				{ id: srv.id, url: "http://srv:3301", hasToken: true, enabled: false },
				{ id: box.id, url: "http://box:3301", hasToken: true, enabled: true },
			],
		});
		expect(setServerEnabled(off, "nope", true)).toBeNull();
		expect(removeServer(off, srv.id).servers.map((s) => s.id)).toEqual([box.id]);
	});

	it("keeps the saved token when none is given for the same server, and needs one for a new server", () => {
		const first = saved(parseConnectionFile(null), { url: "http://srv:3301", token: "orc_abc" });
		const id = first.servers[0].id;
		const off = setServerEnabled(first, id, false)!;
		// Saved again by address or by id: the same server, switched on, with its token.
		const again = saved(off, { url: "http://srv:3301" });
		expect(again.servers).toHaveLength(1);
		expect(again.servers[0]).toMatchObject({ id, enabled: true });
		expect(savedToken(again, "http://srv:3301", crypto)).toBe("orc_abc");
		const moved = saved(off, { id, url: "http://srv:4000" });
		expect(moved.servers[0]).toMatchObject({ id, url: "http://srv:4000" });
		expect(savedToken(moved, "", crypto, id)).toBe("orc_abc");

		expect(saveServer(off, { url: "http://other:3301" }, crypto, newId)).toEqual({ error: "Enter this computer's token for the server." });
		expect(saveServer(off, { id: "gone", url: "http://other:3301", token: "t" }, crypto, newId)).toEqual({ error: "That server is not saved any more." });
		const two = saved(first, { url: "http://box:3301", token: "t" });
		expect(saveServer(two, { id: two.servers[1].id, url: "http://srv:3301" }, crypto, newId)).toEqual({ error: "A server with this address is already saved." });
	});

	it("keeps the token as is where encryption is unavailable", () => {
		const file = saved(parseConnectionFile(null), { url: "http://srv:3301", token: "orc_abc" }, noCrypto);
		expect(file.servers[0]).toMatchObject({ token: "orc_abc", plain: true });
		expect(planDaemons(file, {}, noCrypto).daemons[1]).toMatchObject({ kind: "remote", token: "orc_abc" });
	});

	it("says so when a saved token cannot be decrypted, and still connects to the rest", () => {
		const file = parseConnectionFile(JSON.stringify({ local: true, servers: [{ id: "s", url: "http://srv", token: "garbage", enabled: true }] }));
		const { daemons } = planDaemons(file, {}, crypto);
		expect(daemons[0]).toEqual({ id: "local", kind: "local" });
		expect(daemons[1]).toMatchObject({ id: "s", kind: "failed", url: "http://srv", message: expect.stringContaining("Enter it again") });
	});

	it("lets ORC_REMOTE_URL choose the one server for the run", () => {
		const file = saved(parseConnectionFile(null), { url: "http://srv:3301", token: "orc_abc" });
		const plan = planDaemons(file, { ORC_REMOTE_URL: "192.168.1.50:3301", ORC_REMOTE_TOKEN: "orc_t" }, crypto);
		expect(plan).toEqual({ daemons: [{ id: "env", kind: "remote", url: "http://192.168.1.50:3301", token: "orc_t" }], fromEnv: true });
		expect(connectionsView(file, plan).fromEnv).toEqual({ url: "http://192.168.1.50:3301" });
		expect(planDaemons(file, { ORC_REMOTE_URL: "ftp://x" }, crypto).daemons[0]).toMatchObject({ kind: "failed", message: expect.stringContaining("ORC_REMOTE_URL") });
	});
});
