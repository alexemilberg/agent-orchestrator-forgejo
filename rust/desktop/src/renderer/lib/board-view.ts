const WONT_DO_KEY = "orc.board.wontDoOpen";

/** Whether the board's Won't do lane is open, kept in this app's storage. It starts folded. */
export function readWontDoOpen(): boolean {
	try {
		return localStorage.getItem(WONT_DO_KEY) === "true";
	} catch {
		return false;
	}
}

export function saveWontDoOpen(open: boolean): void {
	try {
		localStorage.setItem(WONT_DO_KEY, String(open));
	} catch {
		// Storage can be unavailable; the choice then lasts until the board closes.
	}
}
