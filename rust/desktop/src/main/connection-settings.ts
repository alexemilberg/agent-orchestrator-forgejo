// Which daemons the app connects to: its own, any number of servers, or
// both. Kept in `<userData>/connection.json` (userData is pinned under ~/.orc).
//
// - Each server's token is encrypted with Electron's safeStorage (the OS
//   keychain). Where that is unavailable it is kept as is, in a file only
//   the user can read.
// - A server can be saved but switched off; so can this computer's daemon.
// - `ORC_REMOTE_URL` (with `ORC_REMOTE_TOKEN`) connects to that one server
//   for this run instead, without touching the file, for trying a server out
//   or scripting.
// - Files from before several daemons (`{ active, servers }`) read as the
//   one daemon they chose.

import { ENV_DAEMON, LOCAL_DAEMON } from "../shared/daemon-ids";
import type { ConnectionsView } from "../shared/bridge";
import { normalizeServerUrl } from "./remote";

export interface SavedServer {
	id: string;
	url: string;
	/** The token, encrypted (base64) unless `plain`. */
	token: string;
	plain?: boolean;
	/** Connected to while the app runs. */
	enabled: boolean;
}

export interface ConnectionFile {
	/** Whether the app starts and uses this computer's own daemon. */
	local: boolean;
	servers: SavedServer[];
}

export interface TokenCrypto {
	available(): boolean;
	encrypt(text: string): string;
	decrypt(stored: string): string;
}

/** One daemon to connect to this run. */
export type DaemonPlan =
	| { id: typeof LOCAL_DAEMON; kind: "local" }
	| { id: string; kind: "remote"; url: string; token: string }
	/** A server that cannot be connected to as saved (an unreadable token, a bad ORC_REMOTE_URL). */
	| { id: string; kind: "failed"; url: string; message: string };

export interface Plan {
	daemons: DaemonPlan[];
	/** ORC_REMOTE_URL chose the daemon for this run; Settings cannot change it. */
	fromEnv: boolean;
}

const EMPTY: ConnectionFile = { local: true, servers: [] };

function isServer(s: unknown): s is { id: string; url: string; token: string; plain?: unknown; enabled?: unknown } {
	if (typeof s !== "object" || s === null) return false;
	const v = s as Record<string, unknown>;
	return typeof v.id === "string" && v.id !== "" && v.id !== LOCAL_DAEMON && v.id !== ENV_DAEMON && typeof v.url === "string" && typeof v.token === "string";
}

/** Reads the file's contents leniently: anything malformed means "this computer only". */
export function parseConnectionFile(raw: string | null): ConnectionFile {
	if (!raw) return EMPTY;
	let value: Record<string, unknown>;
	try {
		const parsed: unknown = JSON.parse(raw);
		if (typeof parsed !== "object" || parsed === null) return EMPTY;
		value = parsed as Record<string, unknown>;
	} catch {
		return EMPTY;
	}
	const seen = new Set<string>();
	const raws = (Array.isArray(value.servers) ? value.servers : []).filter(isServer).filter((s) => !seen.has(s.id) && seen.add(s.id));
	// Before several daemons: one of them `active`, the others saved for later.
	const legacy = typeof value.local !== "boolean";
	const active = typeof value.active === "string" && raws.some((s) => s.id === value.active) ? value.active : LOCAL_DAEMON;
	const servers = raws.map((s): SavedServer => {
		const server: SavedServer = { id: s.id, url: s.url, token: s.token, enabled: legacy ? s.id === active : s.enabled === true };
		if (s.plain === true) server.plain = true;
		return server;
	});
	return { local: legacy ? active === LOCAL_DAEMON : value.local === true, servers };
}

function readToken(server: SavedServer, crypto: TokenCrypto): string | null {
	try {
		return server.plain ? server.token : crypto.decrypt(server.token);
	} catch {
		return null;
	}
}

/** The daemons for this run: the environment's server, else the file's choices. */
export function planDaemons(file: ConnectionFile, env: Record<string, string | undefined>, crypto: TokenCrypto): Plan {
	const envUrl = env.ORC_REMOTE_URL?.trim();
	if (envUrl) {
		const url = normalizeServerUrl(envUrl);
		const daemon: DaemonPlan = url.ok
			? { id: ENV_DAEMON, kind: "remote", url: url.url, token: env.ORC_REMOTE_TOKEN?.trim() ?? "" }
			: { id: ENV_DAEMON, kind: "failed", url: "", message: `ORC_REMOTE_URL: ${url.reason}` };
		return { daemons: [daemon], fromEnv: true };
	}
	const daemons: DaemonPlan[] = file.local ? [{ id: LOCAL_DAEMON, kind: "local" }] : [];
	for (const server of file.servers) {
		if (!server.enabled) continue;
		const token = readToken(server, crypto);
		daemons.push(
			token === null
				? { id: server.id, kind: "failed", url: server.url, message: "The saved token for this server could not be read on this computer. Enter it again in Settings." }
				: { id: server.id, kind: "remote", url: server.url, token },
		);
	}
	return { daemons, fromEnv: false };
}

/** What Settings shows: never a token. */
export function connectionsView(file: ConnectionFile, plan: Plan): ConnectionsView {
	const env = plan.fromEnv ? plan.daemons[0] : undefined;
	return {
		local: file.local,
		servers: file.servers.map((s) => ({ id: s.id, url: s.url, hasToken: s.token !== "", enabled: s.enabled })),
		...(env ? { fromEnv: { url: env.kind === "local" ? "" : env.url } } : {}),
	};
}

/** The file with this computer's daemon switched on or off. */
export function setLocal(file: ConnectionFile, enabled: boolean): ConnectionFile {
	return { ...file, local: enabled };
}

/** The file with a saved server switched on or off; null when there is no such server. */
export function setServerEnabled(file: ConnectionFile, id: string, enabled: boolean): ConnectionFile | null {
	if (!file.servers.some((s) => s.id === id)) return null;
	return { ...file, servers: file.servers.map((s) => (s.id === id ? { ...s, enabled } : s)) };
}

/** The file without a server. */
export function removeServer(file: ConnectionFile, id: string): ConnectionFile {
	return { ...file, servers: file.servers.filter((s) => s.id !== id) };
}

/**
 * The server a save is about: the one with `id`, else the one already saved
 * with this address.
 */
export function findServer(file: ConnectionFile, url: string, id?: string): SavedServer | undefined {
	return id ? file.servers.find((s) => s.id === id) : file.servers.find((s) => s.url === url);
}

/**
 * The file after saving a server (switched on): a new one, or `id`'s (or the
 * same address's) with a new address or token. A missing `token` keeps the
 * saved one.
 */
export function saveServer(
	file: ConnectionFile,
	input: { id?: string; url: string; token?: string },
	crypto: TokenCrypto,
	newId: () => string,
): { file: ConnectionFile; id: string } | { error: string } {
	const existing = findServer(file, input.url, input.id);
	if (input.id && !existing) return { error: "That server is not saved any more." };
	const clash = file.servers.find((s) => s.url === input.url && s.id !== existing?.id);
	if (clash) return { error: "A server with this address is already saved." };
	let stored: Pick<SavedServer, "token" | "plain">;
	const value = input.token?.trim();
	if (value) {
		stored = crypto.available() ? { token: crypto.encrypt(value) } : { token: value, plain: true };
	} else if (existing) {
		stored = { token: existing.token, plain: existing.plain };
	} else {
		return { error: "Enter this computer's token for the server." };
	}
	const server: SavedServer = { id: existing?.id ?? newId(), url: input.url, ...stored, enabled: true };
	if (!server.plain) delete server.plain;
	const servers = existing ? file.servers.map((s) => (s.id === existing.id ? server : s)) : [...file.servers, server];
	return { file: { ...file, servers }, id: server.id };
}

/** The saved token of the server a save is about, decrypted, if there is one. */
export function savedToken(file: ConnectionFile, url: string, crypto: TokenCrypto, id?: string): string | null {
	const server = findServer(file, url, id);
	return server ? readToken(server, crypto) : null;
}
