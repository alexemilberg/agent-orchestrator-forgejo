// The app can be connected to several daemons at once: this computer's own
// and any number of servers. Each daemon numbers its projects and chats on
// its own, so two daemons can both have a project `orc` or a chat `orc-1`.
//
// The renderer therefore names every project and chat with its daemon in
// front: `<daemonId>:<id>`. Daemon ids are `local`, `env` (ORC_REMOTE_URL) or
// a saved server's UUID, and never contain a colon, so the first colon splits
// them. The daemon itself only ever sees its own ids (lib/api.ts strips the
// prefix before a request goes out).

/** This computer's own daemon, the one the app starts. */
export const LOCAL_DAEMON = "local";

/** The server ORC_REMOTE_URL names for one run. */
export const ENV_DAEMON = "env";

/** `<daemonId>:<id>`. */
export function qualify(daemonId: string, id: string): string {
	return `${daemonId}:${id}`;
}

/** The daemon and its own id from a qualified id; null when it is not one. */
export function splitQualified(qualified: string): { daemonId: string; id: string } | null {
	const at = qualified.indexOf(":");
	if (at <= 0 || at === qualified.length - 1) return null;
	return { daemonId: qualified.slice(0, at), id: qualified.slice(at + 1) };
}

/** The daemon a qualified id belongs to; `local` for one that is not qualified. */
export function daemonOf(qualified: string): string {
	return splitQualified(qualified)?.daemonId ?? LOCAL_DAEMON;
}

/** The daemon's own id, without the prefix. */
export function localId(qualified: string): string {
	return splitQualified(qualified)?.id ?? qualified;
}

/** Daemon ids are short and plain: they go into qualified ids and IPC payloads. */
export function validDaemonId(value: unknown): value is string {
	return typeof value === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(value);
}

/** The longest name a saved server can have. */
export const MAX_SERVER_NAME = 64;
