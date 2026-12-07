// A chat can open in a window of its own: the same chat page, without the
// project sidebar. The main process loads the renderer with a query that
// names the chat; the renderer reads it back to pick what to show. These
// helpers stay free of Electron and the DOM so both sides share them.

/** A chat window's default size: narrower than the main window, which also holds the sidebar. */
export const CHAT_WINDOW_DEFAULT = { width: 900, height: 720 } as const;

export interface ChatWindowTarget {
	projectId: string;
	sessionId: string;
}

/** What a renderer window shows: the full app, or one chat. */
export type WindowRoute = { kind: "main" } | ({ kind: "chat" } & ChatWindowTarget);

const MAX_ID_LENGTH = 256;

function validId(value: unknown): value is string {
	// No control characters: ids end up in a URL query and in window titles.
	return typeof value === "string" && value.length > 0 && value.length <= MAX_ID_LENGTH && !/[\u0000-\u001f\u007f]/.test(value);
}

/** The chat a renderer asked to open, or null when the payload is not one. */
export function validateChatWindowTarget(raw: unknown): ChatWindowTarget | null {
	if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
	const { projectId, sessionId } = raw as Record<string, unknown>;
	if (!validId(projectId) || !validId(sessionId)) return null;
	return { projectId, sessionId };
}

/** The query a chat window loads with. */
export function chatWindowQuery(target: ChatWindowTarget): Record<string, string> {
	return { window: "chat", project: target.projectId, session: target.sessionId };
}

/** Reads `location.search`. Anything that is not a complete chat route is the main app. */
export function windowRoute(search: string): WindowRoute {
	const params = new URLSearchParams(search);
	if (params.get("window") !== "chat") return { kind: "main" };
	const target = validateChatWindowTarget({ projectId: params.get("project"), sessionId: params.get("session") });
	return target ? { kind: "chat", ...target } : { kind: "main" };
}

export interface ScreenArea {
	x: number;
	y: number;
	width: number;
	height: number;
}

/**
 * Where a new chat window goes: centred on the screen area of the window it
 * was opened from, and no larger than that area.
 */
export function chatWindowBounds(area: ScreenArea, size: { width: number; height: number } = CHAT_WINDOW_DEFAULT): ScreenArea {
	const width = Math.min(size.width, area.width);
	const height = Math.min(size.height, area.height);
	return {
		x: Math.round(area.x + (area.width - width) / 2),
		y: Math.round(area.y + (area.height - height) / 2),
		width,
		height,
	};
}
