import { describe, expect, it } from "vitest";
import type { CloneEvent } from "../shared/bridge";
import { streamClone, validateCloneInput } from "./clone-stream";

function sse(chunks: string[], status = 200): typeof fetch {
	return (async () => {
		const body = new ReadableStream<Uint8Array>({
			start(controller) {
				const enc = new TextEncoder();
				for (const c of chunks) controller.enqueue(enc.encode(c));
				controller.close();
			},
		});
		return new Response(body, { status, headers: { "Content-Type": "text/event-stream" } });
	}) as typeof fetch;
}

async function collect(fetchImpl: typeof fetch): Promise<CloneEvent[]> {
	const events: CloneEvent[] = [];
	await streamClone("http://srv", "t", { remoteUrl: "u" }, new AbortController().signal, (e) => events.push(e), fetchImpl);
	return events;
}

describe("streamClone", () => {
	it("forwards progress frames and the result, across chunk boundaries", async () => {
		const events = await collect(
			sse(['data: {"progress":{"phase":"receiving_objects","attempt":1,"percent":5}}\n', "\n:\n\n", 'data: {"result":{"path":"/data/repos/u","remoteUrl":"u","preparationId":"p"}}\n\n']),
		);
		expect(events).toEqual([
			{ progress: { phase: "receiving_objects", attempt: 1, percent: 5 } },
			{ result: { path: "/data/repos/u", remoteUrl: "u", preparationId: "p" } },
		]);
	});

	it("reports a refused request with the daemon's error", async () => {
		const fetchImpl = (async () => new Response(JSON.stringify({ error: "bad_request", code: "GIT_URL_CONTAINS_CREDENTIALS", message: "no" }), { status: 400 })) as typeof fetch;
		expect(await collect(fetchImpl)).toEqual([{ error: { error: "bad_request", code: "GIT_URL_CONTAINS_CREDENTIALS", message: "no" } }]);
	});

	it("says so when the stream ends without a result", async () => {
		const events = await collect(sse(['data: {"progress":{"phase":"counting_objects","attempt":1}}\n\n']));
		expect(events.at(-1)).toMatchObject({ error: { code: "CLONE_INTERRUPTED" } });
	});

	it("reports nothing once aborted", async () => {
		const abort = new AbortController();
		abort.abort();
		const events: CloneEvent[] = [];
		const fetchImpl = (async (_: unknown, init?: RequestInit) => {
			if (init?.signal?.aborted) throw new DOMException("aborted", "AbortError");
			return new Response("");
		}) as typeof fetch;
		await streamClone("http://srv", "t", { remoteUrl: "u" }, abort.signal, (e) => events.push(e), fetchImpl);
		expect(events).toEqual([]);
	});
});

describe("validateCloneInput", () => {
	it("needs a URL and takes optional strings", () => {
		expect(validateCloneInput({ remoteUrl: " git@h:o/r.git ", destinationParent: " ", name: "R" })).toEqual({ ok: true, input: { remoteUrl: "git@h:o/r.git", name: "R" } });
		expect(validateCloneInput({ remoteUrl: "" }).ok).toBe(false);
		expect(validateCloneInput({ remoteUrl: "u", name: 3 }).ok).toBe(false);
		expect(validateCloneInput(null).ok).toBe(false);
	});
});
