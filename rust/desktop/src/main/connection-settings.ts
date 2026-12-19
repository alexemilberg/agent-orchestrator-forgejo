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

import { ENV_DAEMON, LOCAL_DAEMON, MAX_SERVER_NAME } from "../shared/daemon-ids";
import type { ConnectionsView } from "../shared/bridge";
import { normalizeServerUrl } from "./remote";

export interface SavedServer {
	id: string;
	url: string;
	/** What the app calls the server; its address when unset. */
	name?: string;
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
	| { id: string; kind: "remote"; url: string; token: string; name?: string }
	/** A server that cannot be connected to as saved (an unreadable token, a bad ORC_REMOTE_URL). */
	| { id: string; kind: "failed"; url: string; message: string; name?: string };

/** What the app calls its own daemon; no server can take this name. */
export const LOCAL_LABEL = "This computer";

/** A name as saved: trimmed, on one line and capped (by character); undefined for none. */
export function cleanServerName(value: unknown): string | undefined {
	if (typeof value !== "string") return undefined;
	const name = Array.from(value.replace(/\s+/g, " ").trim()).slice(0, MAX_SERVER_NAME).join("").trim();
	return name || undefined;
}

/**
 * Why a server (`id`, or a new one) cannot have this name: it is this
 * computer's, or another server's (case aside). Null when it can.
 */
export function serverNameError(file: ConnectionFile, name: unknown, id?: string): string | null {
	const clean = cleanServerName(name)?.toLowerCase();
	if (!clean) return null;
	if (clean === LOCAL_LABEL.toLowerCase()) return `"${LOCAL_LABEL}" is this computer's name; choose another.`;
	const other = file.servers.find((s) => s.id !== id && s.name?.toLowerCase() === clean);
	return other ? `Another server is already called "${other.name}".` : null;
}

export interface Plan {
	daemons: DaemonPlan[];
	/** ORC_REMOTE_URL chose the daemon for this run; Settings cannot change it. */
	fromEnv: boolean;
}

const EMPTY: ConnectionFile = { local: true, servers: [] };

function isServer(s: unknown): s is { id: string; url: string; token: string; name?: unknown; plain?: unknown; enabled?: unknown } {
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
		const name = cleanServerName(s.name);
		if (name) server.name = name;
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
		const named = server.name ? { name: server.name } : {};
		daemons.push(
			token === null
				? { id: server.id, kind: "failed", url: server.url, message: "The saved token for this server could not be read on this computer. Enter it again in Settings.", ...named }
				: { id: server.id, kind: "remote", url: server.url, token, ...named },
		);
	}
	return { daemons, fromEnv: false };
}

/** What Settings shows: never a token. */
export function connectionsView(file: ConnectionFile, plan: Plan): ConnectionsView {
	const env = plan.fromEnv ? plan.daemons[0] : undefined;
	return {
		local: file.local,
		servers: file.servers.map((s) => ({ id: s.id, url: s.url, ...(s.name ? { name: s.name } : {}), hasToken: s.token !== "", enabled: s.enabled })),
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

/** The file with a saved server renamed (no name: its address), nothing else about it changed. */
export function renameServer(file: ConnectionFile, id: string, name: unknown): { file: ConnectionFile } | { error: string } {
	if (!file.servers.some((s) => s.id === id)) return { error: "That server is not saved any more." };
	const error = serverNameError(file, name, id);
	if (error) return { error };
	const clean = cleanServerName(name);
	return { file: { ...file, servers: file.servers.map((s) => (s.id === id ? withName(s, clean) : s)) } };
}

/**
 * Whether a save changes only a saved server's name: same address, no new
 * token, a different name, and a token that can still be read. Such a save
 * renames without connecting anew (so it works while the server is down) and
 * leaves it on or off; any other save tests the server and switches it on.
 */
export function isRenameOnly(file: ConnectionFile, input: { id?: string; url: string; token?: string; name?: string }, crypto: TokenCrypto): boolean {
	if (!input.id || input.name === undefined || input.token?.trim()) return false;
	const existing = file.servers.find((s) => s.id === input.id);
	if (!existing || existing.url !== input.url) return false;
	if (cleanServerName(input.name) === existing.name) return false;
	return readToken(existing, crypto) !== null;
}

function withName(server: SavedServer, name: string | undefined): SavedServer {
	const next = { ...server };
	if (name) next.name = name;
	else delete next.name;
	return next;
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
 * saved one; a missing `name` keeps the saved name, an empty one clears it.
 */
export function saveServer(
	file: ConnectionFile,
	input: { id?: string; url: string; token?: string; name?: string },
	crypto: TokenCrypto,
	newId: () => string,
): { file: ConnectionFile; id: string } | { error: string } {
	const existing = findServer(file, input.url, input.id);
	if (input.id && !existing) return { error: "That server is not saved any more." };
	const clash = file.servers.find((s) => s.url === input.url && s.id !== existing?.id);
	if (clash) return { error: "A server with this address is already saved." };
	const nameError = input.name === undefined ? null : serverNameError(file, input.name, existing?.id);
	if (nameError) return { error: nameError };
	let stored: Pick<SavedServer, "token" | "plain">;
	const value = input.token?.trim();
	if (value) {
		stored = crypto.available() ? { token: crypto.encrypt(value) } : { token: value, plain: true };
	} else if (existing) {
		stored = { token: existing.token, plain: existing.plain };
	} else {
		return { error: "Enter this computer's token for the server." };
	}
	const name = input.name === undefined ? existing?.name : cleanServerName(input.name);
	const server = withName({ id: existing?.id ?? newId(), url: input.url, ...stored, enabled: true }, name);
	if (!server.plain) delete server.plain;
	const servers = existing ? file.servers.map((s) => (s.id === existing.id ? server : s)) : [...file.servers, server];
	return { file: { ...file, servers }, id: server.id };
}

/** The saved token of the server a save is about, decrypted, if there is one. */
export function savedToken(file: ConnectionFile, url: string, crypto: TokenCrypto, id?: string): string | null {
	const server = findServer(file, url, id);
	return server ? readToken(server, crypto) : null;
}
