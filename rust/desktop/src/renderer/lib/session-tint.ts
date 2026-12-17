import type { SessionView } from "../../shared/bridge";

/**
 * A colour for a sidebar chat row that is not open, when there is something
 * to notice: blue while it works, amber while it waits on the user, green
 * when a turn finished unseen, red when it finished unseen with an error or
 * the agent exited. Undefined for a quiet chat, which keeps the sidebar's own
 * background. Strong on purpose so it catches the eye; the glyph keeps the
 * meaning by shape, so colour is never the only signal.
 */
/**
 * `row` styles the chat row; `action` gives a row action (End chat) the row's
 * text colour at rest, so it reads on the fill instead of muted grey, and the
 * usual red under the pointer or focus.
 */
export interface RowTint {
	row: string;
	/** The row's text colour alone, for a row action with no hover colour of its own (Mark as done). */
	text: string;
	action: string;
}

export function sessionRowTint(session: Pick<SessionView, "status" | "lastTurnError">, unseen: boolean): RowTint | undefined {
	// Each row: a bright fill with bold text in a dark shade of the same hue (white on red), which reads
	// better than white on these light fills. The fill is near full strength so the dark
	// text keeps its contrast. Classes are written out in full so Tailwind finds them.
	if (session.status === "working")
		return {
			row: "font-semibold text-blue-950 hover:text-blue-950 group-hover/chat:text-blue-950 bg-status-working/85 hover:bg-status-working group-hover/chat:bg-status-working",
			text: "text-blue-950",
			action: "text-blue-950 hover:text-destructive focus-visible:text-destructive",
		};
	if (session.status === "needs_input")
		return {
			row: "font-semibold text-amber-900 hover:text-amber-900 group-hover/chat:text-amber-900 bg-status-in-review/85 hover:bg-status-in-review group-hover/chat:bg-status-in-review",
			text: "text-amber-900",
			action: "text-amber-900 hover:text-destructive focus-visible:text-destructive",
		};
	if (!unseen) return undefined;
	if (session.status === "exited" || session.lastTurnError)
		// White, not dark red: the red fill is dark enough that white reads better.
		return {
			row: "font-semibold text-white hover:text-white group-hover/chat:text-white bg-status-exited/85 hover:bg-status-exited group-hover/chat:bg-status-exited",
			// Stays white on hover: the usual red would vanish into the red fill.
			text: "text-white",
			action: "text-white hover:text-white focus-visible:text-white",
		};
	return {
		row: "font-semibold text-green-900 hover:text-green-900 group-hover/chat:text-green-900 bg-status-ready/85 hover:bg-status-ready group-hover/chat:bg-status-ready",
		text: "text-green-900",
		action: "text-green-900 hover:text-destructive focus-visible:text-destructive",
	};
}
