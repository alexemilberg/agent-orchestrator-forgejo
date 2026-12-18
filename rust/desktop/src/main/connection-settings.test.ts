import { describe, expect, it } from "vitest";
import { chooseLocal, chooseServer, connectionView, parseConnectionFile, resolveConnection, savedToken, type TokenCrypto } from "./connection-settings";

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

describe("connection settings", () => {
	it("reads a missing or broken file as the local daemon", () => {
		expect(parseConnectionFile(null)).toEqual({ active: "local", servers: [] });
		expect(parseConnectionFile("{nope")).toEqual({ active: "local", servers: [] });
		expect(parseConnectionFile('{"active":"gone","servers":[]}').active).toBe("local");
		expect(resolveConnection(parseConnectionFile(null), {}, crypto)).toEqual({ mode: "local" });
	});

	it("saves a server with its token encrypted, and reads it back", () => {
		const file = chooseServer(parseConnectionFile(null), "http://srv:3301", " orc_abc ", crypto, newId);
		if ("error" in file) throw new Error(file.error);
		expect(JSON.stringify(file)).not.toContain("orc_abc");
		const round = parseConnectionFile(JSON.stringify(file));
		expect(resolveConnection(round, {}, crypto)).toEqual({ mode: "remote", url: "http://srv:3301", token: "orc_abc", fromEnv: false });
		expect(savedToken(round, "http://srv:3301", crypto)).toBe("orc_abc");
		expect(connectionView(round, { mode: "remote", url: "http://srv:3301", token: "orc_abc", fromEnv: false })).toEqual({
			mode: "remote",
			server: { url: "http://srv:3301", hasToken: true },
			fromEnv: false,
		});
	});

	it("keeps the saved token when none is given for the same server, and needs one for a new server", () => {
		const first = chooseServer(parseConnectionFile(null), "http://srv:3301", "orc_abc", crypto, newId);
		if ("error" in first) throw new Error(first.error);
		const local = chooseLocal(first);
		expect(resolveConnection(local, {}, crypto)).toEqual({ mode: "local" });
		expect(connectionView(local, { mode: "local" }).server).toEqual({ url: "http://srv:3301", hasToken: true });
		const again = chooseServer(local, "http://srv:3301", undefined, crypto, newId);
		if ("error" in again) throw new Error(again.error);
		expect(again.servers[0].id).toBe(first.servers[0].id);
		expect(savedToken(again, "http://srv:3301", crypto)).toBe("orc_abc");
		expect(chooseServer(local, "http://other:3301", undefined, crypto, newId)).toEqual({ error: "Enter this computer's token for the server." });
	});

	it("keeps the token as is where encryption is unavailable", () => {
		const file = chooseServer(parseConnectionFile(null), "http://srv:3301", "orc_abc", noCrypto, newId);
		if ("error" in file) throw new Error(file.error);
		expect(file.servers[0]).toMatchObject({ token: "orc_abc", plain: true });
		expect(resolveConnection(file, {}, noCrypto)).toMatchObject({ mode: "remote", token: "orc_abc" });
	});

	it("says so when a saved token cannot be decrypted", () => {
		const file = parseConnectionFile(JSON.stringify({ active: "s", servers: [{ id: "s", url: "http://srv", token: "garbage" }] }));
		expect(resolveConnection(file, {}, crypto)).toMatchObject({ error: expect.stringContaining("Enter it again") });
	});

	it("lets ORC_REMOTE_URL choose the server for the run", () => {
		const file = chooseLocal(parseConnectionFile(null));
		expect(resolveConnection(file, { ORC_REMOTE_URL: "192.168.1.50:3301", ORC_REMOTE_TOKEN: "orc_t" }, crypto)).toEqual({
			mode: "remote",
			url: "http://192.168.1.50:3301",
			token: "orc_t",
			fromEnv: true,
		});
		expect(resolveConnection(file, { ORC_REMOTE_URL: "ftp://x" }, crypto)).toMatchObject({ error: expect.stringContaining("ORC_REMOTE_URL") });
	});
});
