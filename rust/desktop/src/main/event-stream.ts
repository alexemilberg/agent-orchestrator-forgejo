// Follows the daemon's change stream (`GET /api/v1/events`) from the main
// process and hands each change to `onEvent`.
//
// The first connection starts at the head (`after=latest`): the renderer
// loads current state itself when the daemon becomes ready. Every frame's id
// is remembered, so a reconnect (`after=<last seq>`) replays exactly what was
// missed. A dropped stream reconnects with backoff until `stop()`.

import type { ChangeEvent } from "../shared/bridge";
import { SseParser, reconnectDelay } from "./daemon-protocol";

export interface EventStreamOptions {
	onEvent: (event: ChangeEvent) => void;
}

export class EventStream {
	private abort: AbortController | null = null;
	private lastSeq: number | null = null;
	/** Bumped by start/stop, so an old loop notices it has been replaced. */
	private generation = 0;
	/** Which daemon the cursor belongs to: `local`, or the server's URL. */
	private source: string | null = null;

	constructor(private readonly opts: EventStreamOptions) {}

	/**
	 * Follows the daemon at `baseUrl`. `source` names which daemon it is (the
	 * local one keeps its database across restarts on new ports); another
	 * daemon than before starts again from its head.
	 */
	start(baseUrl: string, token: string, source: string): void {
		this.stop();
		if (source !== this.source) this.lastSeq = null;
		this.source = source;
		void this.run(++this.generation, baseUrl, token);
	}

	stop(): void {
		this.generation++;
		this.abort?.abort();
		this.abort = null;
	}

	private async run(generation: number, baseUrl: string, token: string): Promise<void> {
		let attempt = 0;
		while (generation === this.generation) {
			const abort = new AbortController();
			this.abort = abort;
			try {
				const after = this.lastSeq === null ? "latest" : String(this.lastSeq);
				const res = await fetch(`${baseUrl}/api/v1/events?after=${after}`, {
					headers: { Authorization: `Bearer ${token}`, Accept: "text/event-stream" },
					signal: abort.signal,
				});
				if (!res.ok || !res.body) throw new Error(`event stream answered ${res.status}`);
				attempt = 0;
				const parser = new SseParser();
				const decoder = new TextDecoder();
				const reader = res.body.getReader();
				for (;;) {
					const { done, value } = await reader.read();
					if (done) break;
					for (const frame of parser.push(decoder.decode(value, { stream: true }))) {
						if (generation !== this.generation) return;
						this.handle(frame.id, frame.event, frame.data);
					}
				}
			} catch {
				// Aborted, refused or dropped: retry below unless stopped.
			}
			if (generation !== this.generation) return;
			await new Promise((resolve) => setTimeout(resolve, reconnectDelay(attempt++)));
		}
	}

	private handle(id: string | undefined, event: string | undefined, data: string): void {
		if (id !== undefined) {
			const seq = Number(id);
			if (Number.isInteger(seq) && seq >= 0) this.lastSeq = seq;
		}
		if (event === "cursor" || event === "heartbeat" || !data) return;
		try {
			this.opts.onEvent(JSON.parse(data) as ChangeEvent);
		} catch {
			// A malformed frame is skipped; its id still moved the cursor.
		}
	}
}
