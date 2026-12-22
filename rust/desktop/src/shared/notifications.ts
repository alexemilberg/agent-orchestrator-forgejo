// What the desktop notifies about, chosen in Settings → Notifications. The
// main process keeps the choices and shows the notifications.

export interface NotificationSettings {
	/** A chat waits for an approval or an answer. */
	needsInput: boolean;
	/** A chat's work ended: finished or failed. */
	finished: boolean;
}

export const DEFAULT_NOTIFICATIONS: NotificationSettings = { needsInput: true, finished: true };

/** The settings from a file or the renderer; anything missing or malformed stays as in `base`. */
export function parseNotificationSettings(raw: unknown, base = DEFAULT_NOTIFICATIONS): NotificationSettings {
	const value = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
	const read = (key: keyof NotificationSettings): boolean => {
		const chosen = value[key];
		return typeof chosen === "boolean" ? chosen : base[key];
	};
	return { needsInput: read("needsInput"), finished: read("finished") };
}

/** A chat to show in the main window. Ids are qualified; a plain chat's `projectId` is empty. */
export interface ChatToOpen {
	projectId: string;
	sessionId: string;
}
