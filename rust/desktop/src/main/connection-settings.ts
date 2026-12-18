// Which daemon the app uses: its own, or a server's. Kept in
// `<userData>/connection.json` (userData is pinned under ~/.orc).
//
// - The server's token is encrypted with Electron's safeStorage (the OS
//   keychain). Where that is unavailable it is kept as is, in a file only
//   the user can read.
// - Saved as a list of servers with one active, so the app can later offer
//   several; today Settings keeps one.
// - `ORC_REMOTE_URL` (with `ORC_REMOTE_TOKEN`) picks a server for this run
//   without touching the file, for trying a server out or scripting.

import { normalizeServerUrl } from "./remote";
import type { ConnectionView } from "../shared/bridge";

export interface SavedServer {
	id: string;
	url: string;
	/** The token, encrypted (base64) unless `plain`. */
	token: string;
	plain?: boolean;
}

export interface ConnectionFile {
	/** `local`, or a server's id. */
	active: string;
	servers: SavedServer[];
}

export interface TokenCrypto {
	available(): boolean;
	encrypt(text: string): string;
	decrypt(stored: string): string;
}

/** Where the app connects this run. */
export type Connection = { mode: "local" } | { mode: "remote"; url: string; token: string; fromEnv: boolean };

const EMPTY: ConnectionFile = { active: "local", servers: [] };

/** Reads the file's contents leniently: anything malformed means "local". */
export function parseConnectionFile(raw: string | null): ConnectionFile {
	if (!raw) return EMPTY;
	try {
		const value = JSON.parse(raw) as Partial<ConnectionFile>;
		const servers = Array.isArray(value.servers)
			? value.servers.filter(
					(s): s is SavedServer => typeof s === "object" && s !== null && typeof s.id === "string" && typeof s.url === "string" && typeof s.token === "string",
				)
			: [];
		const active = typeof value.active === "string" && (value.active === "local" || servers.some((s) => s.id === value.active)) ? value.active : "local";
		return { active, servers };
	} catch {
		return EMPTY;
	}
}

/** The connection for this run: the environment's server, else the file's choice. */
export function resolveConnection(file: ConnectionFile, env: Record<string, string | undefined>, crypto: TokenCrypto): Connection | { error: string } {
	const envUrl = env.ORC_REMOTE_URL?.trim();
	if (envUrl) {
		const url = normalizeServerUrl(envUrl);
		if (!url.ok) return { error: `ORC_REMOTE_URL: ${url.reason}` };
		return { mode: "remote", url: url.url, token: env.ORC_REMOTE_TOKEN?.trim() ?? "", fromEnv: true };
	}
	const server = file.servers.find((s) => s.id === file.active);
	if (!server) return { mode: "local" };
	try {
		return { mode: "remote", url: server.url, token: server.plain ? server.token : crypto.decrypt(server.token), fromEnv: false };
	} catch {
		return { error: "The saved server token could not be read on this computer. Enter it again in Settings." };
	}
}

/** What Settings shows: never the token. */
export function connectionView(file: ConnectionFile, connection: Connection): ConnectionView {
	const saved = file.servers[0];
	const server = connection.mode === "remote" ? { url: connection.url, hasToken: connection.token !== "" } : saved ? { url: saved.url, hasToken: saved.token !== "" } : undefined;
	return { mode: connection.mode, server, fromEnv: connection.mode === "remote" && connection.fromEnv };
}

/** The file after choosing the local daemon: the server stays saved for later. */
export function chooseLocal(file: ConnectionFile): ConnectionFile {
	return { ...file, active: "local" };
}

/**
 * The file after choosing the server at `url`. A missing `token` keeps the
 * saved one when the address is the same.
 */
export function chooseServer(file: ConnectionFile, url: string, token: string | undefined, crypto: TokenCrypto, newId: () => string): ConnectionFile | { error: string } {
	const existing = file.servers.find((s) => s.url === url);
	let stored: Pick<SavedServer, "token" | "plain">;
	if (token !== undefined && token.trim() !== "") {
		const value = token.trim();
		stored = crypto.available() ? { token: crypto.encrypt(value) } : { token: value, plain: true };
	} else if (existing) {
		stored = { token: existing.token, plain: existing.plain };
	} else {
		return { error: "Enter this computer's token for the server." };
	}
	const server: SavedServer = { id: existing?.id ?? newId(), url, ...stored };
	if (!server.plain) delete server.plain;
	// One server for now: the new one replaces any other.
	return { active: server.id, servers: [server] };
}

/** The saved token for `url`, decrypted, if there is one. */
export function savedToken(file: ConnectionFile, url: string, crypto: TokenCrypto): string | null {
	const server = file.servers.find((s) => s.url === url);
	if (!server) return null;
	try {
		return server.plain ? server.token : crypto.decrypt(server.token);
	} catch {
		return null;
	}
}
