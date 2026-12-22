import { describe, expect, it } from "vitest";
import { closeAction, closeStep, countRunning, parseWindowFile, runningNote } from "./window-close";

describe("parseWindowFile", () => {
	it("reads what was saved and ignores anything malformed", () => {
		expect(parseWindowFile('{"closeAction":"ask","trayNoticeShown":true}')).toEqual({ closeAction: "ask", trayNoticeShown: true });
		expect(parseWindowFile('{"closeAction":"explode","trayNoticeShown":"yes"}')).toEqual({});
		for (const raw of [null, "", "{", "null", "[]", "3"]) expect(parseWindowFile(raw)).toEqual({});
	});
});

describe("closeAction", () => {
	it("defaults to the tray, except on Linux", () => {
		expect(closeAction({}, "win32")).toBe("tray");
		expect(closeAction({}, "darwin")).toBe("tray");
		expect(closeAction({}, "linux")).toBe("quit");
		expect(closeAction({ closeAction: "tray" }, "linux")).toBe("tray");
		expect(closeAction({ closeAction: "quit" }, "win32")).toBe("quit");
	});
});

describe("closeStep", () => {
	const main = { main: true, last: true };
	const mainWithChats = { main: true, last: false };
	const chat = { main: false, last: false };
	const lastChat = { main: false, last: true };

	it("hides the main window, whatever else is open", () => {
		expect(closeStep(main, "tray", true)).toBe("hide");
		expect(closeStep(mainWithChats, "tray", true)).toBe("hide");
	});

	it("just closes chat windows, even the last one", () => {
		for (const action of ["tray", "ask"] as const) {
			expect(closeStep(chat, action, true)).toBe("close");
			expect(closeStep(lastChat, action, true)).toBe("close");
		}
	});

	it("asks for the main window only", () => {
		expect(closeStep(main, "ask", true)).toBe("ask");
		expect(closeStep(mainWithChats, "ask", true)).toBe("ask");
	});

	it("quits with the last window", () => {
		expect(closeStep(main, "quit", true)).toBe("quit");
		expect(closeStep(mainWithChats, "quit", true)).toBe("close");
		expect(closeStep(chat, "quit", true)).toBe("close");
		expect(closeStep(lastChat, "quit", true)).toBe("quit");
	});

	it("never hides without a tray icon", () => {
		for (const action of ["tray", "ask"] as const) {
			expect(closeStep(main, action, false)).toBe("quit");
			expect(closeStep(lastChat, action, false)).toBe("quit");
		}
	});
});

describe("running chats", () => {
	it("counts chats that are working or waiting for an answer", () => {
		const chat = (status: string, isTerminated = false) => ({ status, isTerminated });
		expect(countRunning([chat("working"), chat("needs_input"), chat("idle"), chat("done"), chat("exited"), chat("working", true)])).toBe(2);
	});

	it("says how many", () => {
		expect(runningNote(0)).toBeNull();
		expect(runningNote(1)).toBe("1 chat is still running.");
		expect(runningNote(3)).toBe("3 chats are still running.");
	});
});
