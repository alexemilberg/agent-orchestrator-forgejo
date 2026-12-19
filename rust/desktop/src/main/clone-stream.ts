// Follows the daemon's clone (`POST /api/v1/projects/clone/prepare/stream`)
// for the renderer: each progress frame, then one result or error. Aborting
// the request is how a clone is cancelled; the daemon then ends git and
// removes its staging folder.

import type { ApiErrorBody, CloneEvent, CloneInput } from "../shared/bridge";
import { SseParser } from "./daemon-protocol";

function errorEvent(code: string, message: string): CloneEvent {
	return { error: { error: "clone_failed", code, message } };
}

/** Reads a clone's input from the renderer: a URL, and optionally a parent folder and a name. */
export function validateCloneInput(value: unknown): { ok: true; input: CloneInput } | { ok: false; reason: string } {
	if (typeof value !== "object" || value === null) return { ok: false, reason: "clone input must be an object" };
	const v = value as Record<string, unknown>;
	if (typeof v.remoteUrl !== "string" || !v.remoteUrl.trim()) return { ok: false, reason: "remoteUrl is required" };
	const input: CloneInput = { remoteUrl: v.remoteUrl.trim() };
	for (const key of ["destinationParent", "name"] as const) {
		const field = v[key];
		if (field === undefined || field === null) continue;
		if (typeof field !== "string") return { ok: false, reason: `${key} must be a string` };
		if (field.trim()) input[key] = field.trim();
	}
	return { ok: true, input };
}

/**
 * Runs one clone and reports what the daemon streams. Resolves once the last
 * frame is out (always exactly one result or error, unless aborted).
 */
export async function streamClone(
	baseUrl: string,
	token: string,
	input: CloneInput,
	signal: AbortSignal,
	onEvent: (event: CloneEvent) => void,
	fetchImpl: typeof fetch = fetch,
): Promise<void> {
	let res: Response;
	try {
		res = await fetchImpl(`${baseUrl}/api/v1/projects/clone/prepare/stream`, {
			method: "POST",
			headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json", Accept: "text/event-stream" },
			body: JSON.stringify({ remoteUrl: input.remoteUrl, destinationParent: input.destinationParent }),
			signal,
		});
	} catch (err) {
		if (signal.aborted) return;
		onEvent(errorEvent("DAEMON_UNREACHABLE", err instanceof Error ? err.message : String(err)));
		return;
	}
	if (!res.ok || !res.body) {
		const body = (await res.json().catch(() => null)) as ApiErrorBody | null;
		onEvent({ error: body?.code ? body : { error: "clone_failed", code: "CLONE_FAILED", message: `The daemon answered ${res.status}.` } });
		return;
	}
	const parser = new SseParser();
	const decoder = new TextDecoder();
	const reader = res.body.getReader();
	let finished = false;
	try {
		for (;;) {
			const { done, value } = await reader.read();
			if (done) break;
			for (const frame of parser.push(decoder.decode(value, { stream: true }))) {
				if (!frame.data) continue;
				let event: CloneEvent;
				try {
					event = JSON.parse(frame.data) as CloneEvent;
				} catch {
					continue;
				}
				if ("result" in event || "error" in event) finished = true;
				onEvent(event);
			}
		}
	} catch (err) {
		if (signal.aborted) return;
		if (!finished) onEvent(errorEvent("DAEMON_UNREACHABLE", err instanceof Error ? err.message : String(err)));
		return;
	}
	if (!finished && !signal.aborted) onEvent(errorEvent("CLONE_INTERRUPTED", "The clone stopped before it finished; the daemon may have restarted."));
}
