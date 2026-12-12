/**
 * The details rail's saved choices. How wide it is is one preference for the
 * whole window. Whether it is open, and which of its sections are open,
 * belongs to the chat: leaving one and coming back shows it as it was left.
 *
 * An older build stored a single open flag for every chat. That flag is the
 * starting point for a chat that has no record of its own.
 */

export const INSPECTOR_PREFS_KEY = "orc.chat-inspector";
export const INSPECTOR_MIN_WIDTH = 240;
export const INSPECTOR_MAX_WIDTH = 520;
export const INSPECTOR_DEFAULT_WIDTH = 300;

export const INSPECTOR_SECTIONS = ["status", "plan", "running", "files", "activity", "workspace"] as const;
export type InspectorSection = (typeof INSPECTOR_SECTIONS)[number];

export interface SessionRail {
	open: boolean;
	sections: Record<InspectorSection, boolean>;
}

export interface InspectorPrefsFile {
	width: number;
	/** Open state for a chat that has no record of its own. */
	defaultOpen: boolean;
	sessions: Record<string, SessionRail>;
}

export interface RailView {
	width: number;
	open: boolean;
	sections: Record<InspectorSection, boolean>;
}

type PrefsStorage = Pick<Storage, "getItem" | "setItem">;

export function defaultSections(): Record<InspectorSection, boolean> {
	return { status: true, plan: true, running: true, files: true, activity: true, workspace: true };
}

export function clampInspectorWidth(value: unknown): number {
	if (typeof value !== "number" || !Number.isFinite(value)) return INSPECTOR_DEFAULT_WIDTH;
	return Math.round(Math.min(INSPECTOR_MAX_WIDTH, Math.max(INSPECTOR_MIN_WIDTH, value)));
}

export function parseInspectorPrefs(raw: string | null): InspectorPrefsFile {
	const empty = emptyPrefs();
	if (!raw) return empty;
	let stored: unknown;
	try {
		stored = JSON.parse(raw);
	} catch {
		return empty;
	}
	if (!stored || typeof stored !== "object" || Array.isArray(stored)) return empty;
	const obj = stored as Record<string, unknown>;
	const defaultOpen = typeof obj.open === "boolean" ? obj.open : true;
	return {
		width: clampInspectorWidth(obj.width),
		defaultOpen,
		sessions: parseSessions(obj.sessions, defaultOpen),
	};
}

export function sessionRail(prefs: InspectorPrefsFile, sessionId: string): SessionRail {
	const stored = prefs.sessions[sessionId];
	if (!stored) return { open: prefs.defaultOpen, sections: defaultSections() };
	return { open: stored.open, sections: { ...stored.sections } };
}

export function railView(prefs: InspectorPrefsFile, sessionId: string): RailView {
	const rail = sessionRail(prefs, sessionId);
	return { width: prefs.width, open: rail.open, sections: rail.sections };
}

/** Remembers whether this chat's rail is open. A chat put back to the default, with every section open, drops its record. */
export function withSessionOpen(prefs: InspectorPrefsFile, sessionId: string, open: boolean): InspectorPrefsFile {
	if (!sessionId) return prefs;
	const current = sessionRail(prefs, sessionId);
	if (current.open === open) return prefs;
	return remember(prefs, sessionId, { open, sections: current.sections });
}

/** Collapses or expands one section of this chat's rail, leaving every other chat alone. */
export function withSectionToggled(prefs: InspectorPrefsFile, sessionId: string, section: InspectorSection): InspectorPrefsFile {
	if (!sessionId || !INSPECTOR_SECTIONS.includes(section)) return prefs;
	const current = sessionRail(prefs, sessionId);
	const sections = { ...current.sections, [section]: !current.sections[section] };
	return remember(prefs, sessionId, { open: current.open, sections });
}

/** Remembers the shared width. Chat records stay as they are. */
export function withWidth(prefs: InspectorPrefsFile, width: number): InspectorPrefsFile {
	const next = clampInspectorWidth(width);
	if (next === prefs.width) return prefs;
	return { ...prefs, width: next };
}

export function loadInspectorPrefs(storage: PrefsStorage | null): InspectorPrefsFile {
	if (!storage) return emptyPrefs();
	try {
		return parseInspectorPrefs(storage.getItem(INSPECTOR_PREFS_KEY));
	} catch {
		return emptyPrefs();
	}
}

export function saveInspectorPrefs(storage: PrefsStorage | null, prefs: InspectorPrefsFile): void {
	if (!storage) return;
	try {
		storage.setItem(INSPECTOR_PREFS_KEY, serializeInspectorPrefs(prefs));
	} catch {
		// Storage can be unavailable; the choice then lasts until the page reloads.
	}
}

export function serializeInspectorPrefs(prefs: InspectorPrefsFile): string {
	const sessions: Record<string, { open: boolean; sections?: Partial<Record<InspectorSection, false>> }> = {};
	for (const [id, rail] of Object.entries(prefs.sessions)) {
		const collapsed = INSPECTOR_SECTIONS.filter((section) => !rail.sections[section]);
		const entry: { open: boolean; sections?: Partial<Record<InspectorSection, false>> } = { open: rail.open };
		if (collapsed.length > 0) {
			entry.sections = {};
			for (const section of collapsed) entry.sections[section] = false;
		}
		sessions[id] = entry;
	}
	return JSON.stringify({
		width: prefs.width,
		open: prefs.defaultOpen,
		...(Object.keys(sessions).length > 0 ? { sessions } : {}),
	});
}

function emptyPrefs(): InspectorPrefsFile {
	return { width: INSPECTOR_DEFAULT_WIDTH, defaultOpen: true, sessions: {} };
}

function parseSessions(value: unknown, defaultOpen: boolean): Record<string, SessionRail> {
	if (!value || typeof value !== "object" || Array.isArray(value)) return {};
	const sessions: Record<string, SessionRail> = {};
	for (const [id, entry] of Object.entries(value as Record<string, unknown>)) {
		const rail = parseSession(entry, defaultOpen);
		if (id && rail) sessions[id] = rail;
	}
	return sessions;
}

function parseSession(value: unknown, defaultOpen: boolean): SessionRail | null {
	if (!value || typeof value !== "object" || Array.isArray(value)) return null;
	const obj = value as Record<string, unknown>;
	const sections = defaultSections();
	if (obj.sections && typeof obj.sections === "object" && !Array.isArray(obj.sections)) {
		const flags = obj.sections as Record<string, unknown>;
		for (const section of INSPECTOR_SECTIONS) {
			if (typeof flags[section] === "boolean") sections[section] = flags[section];
		}
	}
	return { open: typeof obj.open === "boolean" ? obj.open : defaultOpen, sections };
}

function remember(prefs: InspectorPrefsFile, sessionId: string, rail: SessionRail): InspectorPrefsFile {
	const existing = prefs.sessions[sessionId];
	if (isDefault(prefs, rail)) {
		if (!existing) return prefs;
		const sessions = { ...prefs.sessions };
		delete sessions[sessionId];
		return { ...prefs, sessions };
	}
	if (existing && sameRail(existing, rail)) return prefs;
	return { ...prefs, sessions: { ...prefs.sessions, [sessionId]: rail } };
}

function isDefault(prefs: InspectorPrefsFile, rail: SessionRail): boolean {
	return rail.open === prefs.defaultOpen && INSPECTOR_SECTIONS.every((section) => rail.sections[section]);
}

function sameRail(a: SessionRail, b: SessionRail): boolean {
	return a.open === b.open && INSPECTOR_SECTIONS.every((section) => a.sections[section] === b.sections[section]);
}
