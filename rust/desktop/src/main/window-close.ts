// What closing a window does: hide to the tray, quit, or ask. The rules and
// the saved file live here, apart from Electron, so they can be tested;
// main.ts acts on them.

import type { SessionView } from "../shared/bridge";
import { isCloseAction, type CloseAction } from "../shared/window-close";

/** `<userData>/window.json` (userData is pinned under ~/.orc). */
export interface WindowFile {
	/** Unset until chosen: the platform's default then applies. */
	closeAction?: CloseAction;
	/** The one-time "orc is still running" notice was shown. */
	trayNoticeShown?: boolean;
}

/** Reads the file's contents leniently: anything malformed counts as unset. */
export function parseWindowFile(raw: string | null): WindowFile {
	try {
		const value = JSON.parse(raw ?? "") as Record<string, unknown> | null;
		const file: WindowFile = {};
		if (isCloseAction(value?.closeAction)) file.closeAction = value.closeAction;
		if (value?.trayNoticeShown === true) file.trayNoticeShown = true;
		return file;
	} catch {
		return {};
	}
}

/**
 * The choice in force. Linux quits unless told otherwise: some desktops show
 * no tray, and the app cannot tell, so hiding there could lose the window.
 */
export function closeAction(file: WindowFile, platform: NodeJS.Platform): CloseAction {
	return file.closeAction ?? (platform === "linux" ? "quit" : "tray");
}

/** `close` lets the window go and the app run on; the others keep it open meanwhile. */
export type CloseStep = "close" | "hide" | "ask" | "quit";

/**
 * What to do when the user closes a window. Only the main window hides or
 * asks. "Quit" quits with the last window, so chats in windows of their own
 * stay open. Without a tray icon there would be no way back from hiding, so
 * the app then quits too.
 */
export function closeStep(window: { main: boolean; last: boolean }, action: CloseAction, trayAvailable: boolean): CloseStep {
	const effective = trayAvailable ? action : "quit";
	if (effective === "quit") return window.last ? "quit" : "close";
	if (!window.main) return "close";
	return effective === "tray" ? "hide" : "ask";
}

/** How many of these chats quitting would cut off: working, or waiting for an answer mid-turn. */
export function countRunning(sessions: readonly Pick<SessionView, "status" | "isTerminated">[]): number {
	return sessions.filter((s) => !s.isTerminated && (s.status === "working" || s.status === "needs_input")).length;
}

/** "1 chat is still running." and so on; null when none is. */
export function runningNote(count: number): string | null {
	if (count <= 0) return null;
	return count === 1 ? "1 chat is still running." : `${count} chats are still running.`;
}
