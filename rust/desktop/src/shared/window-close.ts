/** What closing the main window does (Settings → General). */
export type CloseAction = "tray" | "quit" | "ask";

export const CLOSE_ACTIONS: readonly CloseAction[] = ["tray", "quit", "ask"];

export function isCloseAction(value: unknown): value is CloseAction {
	return typeof value === "string" && (CLOSE_ACTIONS as readonly string[]).includes(value);
}

/** What Settings shows: the choice, and whether there is a tray icon to keep running in. */
export interface CloseSettings {
	action: CloseAction;
	trayAvailable: boolean;
}
