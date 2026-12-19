import type { SessionView } from "../../shared/bridge";

/**
 * A colour for a sidebar chat row that is not open, when there is something
 * to notice: blue while it works, amber while it waits on the user, green
 * when a turn finished unseen, red when it finished unseen with an error or
 * the agent exited. Undefined for a quiet chat, which keeps the sidebar's own
 * background. Strong on purpose so it catches the eye; the glyph keeps the
 * meaning by shape, so colour is never the only signal.
 *
 * Fills, hover fills and text come from the colour theme (rowTintTokens in
 * theme-tokens.ts): the theme's own status hues, with text in a shade of the
 * same hue that clears AA on the fill.
 */
/**
 * `row` styles the chat row; `action` gives a row action (End chat) the row's
 * text colour at rest, so it reads on the fill instead of muted grey, and the
 * row's text under the pointer too: the usual red would not read on every fill.
 */
export interface RowTint {
	row: string;
	/** The row's text colour alone, for a row action with no hover colour of its own (Mark as done). */
	text: string;
	action: string;
}

// Classes are written out in full so Tailwind finds them.
const TINTS = {
	working: {
		row: "font-semibold text-tint-working-foreground hover:text-tint-working-foreground group-hover/chat:text-tint-working-foreground bg-tint-working hover:bg-tint-working-hover group-hover/chat:bg-tint-working-hover",
		text: "text-tint-working-foreground",
		action: "text-tint-working-foreground hover:text-tint-working-foreground focus-visible:text-tint-working-foreground",
	},
	asking: {
		row: "font-semibold text-tint-asking-foreground hover:text-tint-asking-foreground group-hover/chat:text-tint-asking-foreground bg-tint-asking hover:bg-tint-asking-hover group-hover/chat:bg-tint-asking-hover",
		text: "text-tint-asking-foreground",
		action: "text-tint-asking-foreground hover:text-tint-asking-foreground focus-visible:text-tint-asking-foreground",
	},
	ready: {
		row: "font-semibold text-tint-ready-foreground hover:text-tint-ready-foreground group-hover/chat:text-tint-ready-foreground bg-tint-ready hover:bg-tint-ready-hover group-hover/chat:bg-tint-ready-hover",
		text: "text-tint-ready-foreground",
		action: "text-tint-ready-foreground hover:text-tint-ready-foreground focus-visible:text-tint-ready-foreground",
	},
	failed: {
		row: "font-semibold text-tint-failed-foreground hover:text-tint-failed-foreground group-hover/chat:text-tint-failed-foreground bg-tint-failed hover:bg-tint-failed-hover group-hover/chat:bg-tint-failed-hover",
		text: "text-tint-failed-foreground",
		action: "text-tint-failed-foreground hover:text-tint-failed-foreground focus-visible:text-tint-failed-foreground",
	},
} satisfies Record<string, RowTint>;

export function sessionRowTint(session: Pick<SessionView, "status" | "lastTurnError">, unseen: boolean): RowTint | undefined {
	if (session.status === "working") return TINTS.working;
	if (session.status === "needs_input") return TINTS.asking;
	if (!unseen) return undefined;
	if (session.status === "exited" || session.lastTurnError) return TINTS.failed;
	return TINTS.ready;
}
