import { describe, expect, it } from "vitest";
import {
	cleanServerName,
	connectionsView,
	isRenameOnly,
	parseConnectionFile,
	planDaemons,
	removeServer,
	renameServer,
	savedToken,
	saveServer,
	serverNameError,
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

function saved(file: ConnectionFile, input: { id?: string; url: string; token?: string; name?: string }, c = crypto): ConnectionFile {
	const res = saveServer(file, input, c, newId);
	if ("error" in res) throw new Error(res.error);
	return res.file;
}

function renamedFile(file: ConnectionFile, id: string, name: string): ConnectionFile {
	const res = renameServer(file, id, name);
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

	it("names a server, keeps the name across saves, and clears it with an empty one", () => {
		let file = saved(parseConnectionFile(null), { url: "http://srv:3301", token: "orc_abc", name: "  Home \n server  " });
		const id = file.servers[0].id;
		expect(file.servers[0].name).toBe("Home server");
		const round = parseConnectionFile(JSON.stringify(file));
		expect(planDaemons(round, {}, crypto).daemons[1]).toEqual({ id, kind: "remote", url: "http://srv:3301", token: "orc_abc", name: "Home server" });
		expect(connectionsView(round, planDaemons(round, {}, crypto)).servers[0]).toEqual({ id, url: "http://srv:3301", name: "Home server", hasToken: true, enabled: true });

		file = saved(file, { id, url: "http://srv:4000" });
		expect(file.servers[0]).toMatchObject({ url: "http://srv:4000", name: "Home server" });
		file = saved(file, { id, url: "http://srv:4000", name: "  " });
		expect(file.servers[0]).not.toHaveProperty("name");

		const renamed = renamedFile(file, id, "x".repeat(100));
		expect(renamed.servers[0].name).toHaveLength(64);
		expect(renamed.servers[0]).toMatchObject({ url: "http://srv:4000", enabled: true, token: file.servers[0].token });
		expect(renamedFile(renamed, id, "").servers[0]).not.toHaveProperty("name");
		expect(renameServer(renamed, "nope", "x")).toEqual({ error: "That server is not saved any more." });
		// Renaming leaves a switched-off server off.
		const off = setServerEnabled(renamed, id, false)!;
		expect(renamedFile(off, id, "Box").servers[0]).toMatchObject({ name: "Box", enabled: false });

		// A name that is not a string, or blank, is no name.
		const odd = parseConnectionFile(JSON.stringify({ local: true, servers: [{ id: "a", url: "http://a", token: "x", enabled: true, name: 5 }, { id: "b", url: "http://b", token: "x", name: " " }] }));
		expect(odd.servers.every((s) => !("name" in s))).toBe(true);
	});

	it("cuts a long name by character, never inside an emoji", () => {
		expect(cleanServerName(`${"a".repeat(63)}🚀🚀`)).toBe(`${"a".repeat(63)}🚀`);
		expect(cleanServerName(`${"a".repeat(64)}🚀`)).toBe("a".repeat(64));
	});

	it("refuses a name another server has, or this computer's", () => {
		let file = saved(parseConnectionFile(null), { url: "http://a:3301", token: "t", name: "Work" });
		file = saved(file, { url: "http://b:3301", token: "t" });
		const [a, b] = file.servers;
		const taken = 'Another server is already called "Work".';
		expect(saveServer(file, { id: b.id, url: b.url, name: " work " }, crypto, newId)).toEqual({ error: taken });
		expect(saveServer(file, { url: "http://c:3301", token: "t", name: "WORK" }, crypto, newId)).toEqual({ error: taken });
		expect(renameServer(file, b.id, "Work")).toEqual({ error: taken });
		expect(renameServer(file, b.id, "this computer")).toEqual({ error: expect.stringContaining("this computer's name") });
		expect(serverNameError(file, "Work", a.id)).toBeNull();
		expect(serverNameError(file, "", b.id)).toBeNull();
		// A server keeps its own name, also when only its case changes.
		expect(renamedFile(file, a.id, "WORK").servers[0].name).toBe("WORK");
		expect(saved(file, { id: a.id, url: a.url, name: "Work" }).servers[0].name).toBe("Work");
	});

	it("renames without reconnecting only when nothing but the name changes", () => {
		const file = saved(parseConnectionFile(null), { url: "http://srv:3301", token: "orc_abc", name: "Home" });
		const { id, url } = file.servers[0];
		expect(isRenameOnly(file, { id, url, name: "Box" }, crypto)).toBe(true);
		expect(isRenameOnly(file, { id, url, token: "  ", name: "Box" }, crypto)).toBe(true);
		// The same name (after cleaning), or no name sent: a plain save, tested and switched on.
		expect(isRenameOnly(file, { id, url, name: " Home " }, crypto)).toBe(false);
		expect(isRenameOnly(file, { id, url }, crypto)).toBe(false);
		// A new token or address, a new server, or one that is gone.
		expect(isRenameOnly(file, { id, url, token: "orc_new", name: "Box" }, crypto)).toBe(false);
		expect(isRenameOnly(file, { id, url: "http://srv:4000", name: "Box" }, crypto)).toBe(false);
		expect(isRenameOnly(file, { url, name: "Box" }, crypto)).toBe(false);
		expect(isRenameOnly(file, { id: "gone", url, name: "Box" }, crypto)).toBe(false);
		// A token this computer cannot read: the save asks for it again.
		const unreadable = parseConnectionFile(JSON.stringify({ local: true, servers: [{ id: "s", url, token: "garbage", enabled: true }] }));
		expect(isRenameOnly(unreadable, { id: "s", url, name: "Box" }, crypto)).toBe(false);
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
