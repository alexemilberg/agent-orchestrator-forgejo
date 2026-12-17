import { describe, expect, it } from "vitest";
import { chatClosed, onChatClosed } from "./closed-chats";

describe("closed chats", () => {
	it("tells each listener until it unsubscribes", () => {
		const seen: string[] = [];
		const stop = onChatClosed((id) => seen.push(id));
		chatClosed("app-1");
		stop();
		chatClosed("app-2");
		expect(seen).toEqual(["app-1"]);
	});
});
