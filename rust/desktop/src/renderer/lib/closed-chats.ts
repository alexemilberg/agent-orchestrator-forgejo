/**
 * Tells the window a chat was closed here: marked done or ended by the user.
 * The main window leaves a closed chat for its project page (App). Only the
 * user's own action counts, not a chat that ends some other way.
 */
type Listener = (sessionId: string) => void;

const listeners = new Set<Listener>();

export function chatClosed(sessionId: string): void {
	for (const listener of listeners) listener(sessionId);
}

/** Calls `listener` for each chat closed from now on; returns the unsubscribe. */
export function onChatClosed(listener: Listener): () => void {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}
