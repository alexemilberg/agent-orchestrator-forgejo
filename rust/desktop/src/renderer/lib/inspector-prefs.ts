/**
 * The details rail's saved choices. How wide it is is one preference for the
 * whole window. Whether it is open, which view it shows and which sections are
 * open belongs to the chat: leaving one and coming back shows it as it was left.
 * A new chat starts with the rail closed.
 *
 * Older builds stored a shared top-level open flag, and a chat that matched it
 * had no record of its own. When that flag was open, the first load by this
 * build stamps `openBefore`: chats created before then keep starting open, so
 * nobody's rail closes under them on upgrade. A closed flag needs no stamp.
 */

export const INSPECTOR_PREFS_KEY = "orc.chat-inspector";
export const INSPECTOR_MIN_WIDTH = 240;
export const INSPECTOR_MAX_WIDTH = 520;
export const INSPECTOR_DEFAULT_WIDTH = 300;

export const INSPECTOR_SECTIONS = ["status", "plan", "files", "activity", "workspace", "pulls", "uncommitted", "commits"] as const;
export type InspectorSection = (typeof INSPECTOR_SECTIONS)[number];

/** The rail's views; the first is the default. */
export const RAIL_TABS = ["overview", "changes"] as const;
export type RailTab = (typeof RAIL_TABS)[number];

/** The chat a rail belongs to. `createdAt` decides its default for chats from before the upgrade. */
export interface RailChat {
	id: string;
	createdAt?: string;
}

export interface SessionRail {
	open: boolean;
	tab: RailTab;
	sections: Record<InspectorSection, boolean>;
}

export interface InspectorPrefsFile {
	width: number;
	/** Epoch ms. Chats created before this start open; set only when migrating an open legacy flag. */
	openBefore?: number;
	sessions: Record<string, SessionRail>;
}

export interface RailView {
	width: number;
	open: boolean;
	tab: RailTab;
	sections: Record<InspectorSection, boolean>;
}

type PrefsStorage = Pick<Storage, "getItem" | "setItem">;

export function defaultSections(): Record<InspectorSection, boolean> {
	return { status: true, plan: true, files: true, activity: true, workspace: true, pulls: true, uncommitted: true, commits: true };
}

export function clampInspectorWidth(value: unknown): number {
	if (typeof value !== "number" || !Number.isFinite(value)) return INSPECTOR_DEFAULT_WIDTH;
	return Math.round(Math.min(INSPECTOR_MAX_WIDTH, Math.max(INSPECTOR_MIN_WIDTH, value)));
}

export function parseInspectorPrefs(raw: string | null, now: number = Date.now()): InspectorPrefsFile {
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
	const legacyOpen = obj.open === true;
	let openBefore: number | undefined;
	if (legacyOpen) openBefore = now;
	else if (obj.open === undefined && typeof obj.openBefore === "number" && Number.isFinite(obj.openBefore)) {
		openBefore = obj.openBefore;
	}
	const prefs: InspectorPrefsFile = {
		width: clampInspectorWidth(obj.width),
		sessions: parseSessions(obj.sessions, legacyOpen, openBefore === undefined),
	};
	if (openBefore !== undefined) prefs.openBefore = openBefore;
	return prefs;
}

/** Whether a chat with no record of its own starts with the rail open. */
export function defaultOpen(prefs: InspectorPrefsFile, chat: RailChat): boolean {
	if (prefs.openBefore === undefined || !chat.createdAt) return false;
	const created = Date.parse(chat.createdAt);
	return Number.isFinite(created) && created < prefs.openBefore;
}

export function sessionRail(prefs: InspectorPrefsFile, chat: RailChat): SessionRail {
	const stored = prefs.sessions[chat.id];
	if (!stored) return { open: defaultOpen(prefs, chat), tab: RAIL_TABS[0], sections: defaultSections() };
	return { ...stored, sections: { ...stored.sections } };
}

export function railView(prefs: InspectorPrefsFile, chat: RailChat): RailView {
	const rail = sessionRail(prefs, chat);
	return { width: prefs.width, ...rail };
}

/** Remembers whether this chat's rail is open. A chat put back to its defaults drops its record. */
export function withSessionOpen(prefs: InspectorPrefsFile, chat: RailChat, open: boolean): InspectorPrefsFile {
	if (!chat.id) return prefs;
	const current = sessionRail(prefs, chat);
	if (current.open === open) return prefs;
	return remember(prefs, chat, { ...current, open });
}

/** Remembers which view this chat's rail shows. */
export function withTab(prefs: InspectorPrefsFile, chat: RailChat, tab: RailTab): InspectorPrefsFile {
	const current = sessionRail(prefs, chat);
	if (!chat.id || current.tab === tab) return prefs;
	return remember(prefs, chat, { ...current, tab });
}

/** Collapses or expands one section of this chat's rail, leaving every other chat alone. */
export function withSectionToggled(prefs: InspectorPrefsFile, chat: RailChat, section: InspectorSection): InspectorPrefsFile {
	if (!chat.id || !INSPECTOR_SECTIONS.includes(section)) return prefs;
	const current = sessionRail(prefs, chat);
	const sections = { ...current.sections, [section]: !current.sections[section] };
	return remember(prefs, chat, { ...current, sections });
}

/** Remembers the shared width. Chat records stay as they are. */
export function withWidth(prefs: InspectorPrefsFile, width: number): InspectorPrefsFile {
	const next = clampInspectorWidth(width);
	if (next === prefs.width) return prefs;
	return { ...prefs, width: next };
}

/**
 * Reads the saved choices, and writes them straight back when they were stored
 * in an older shape, so a legacy flag is migrated once and its stamp sticks.
 */
export function loadInspectorPrefs(storage: PrefsStorage | null, now: number = Date.now()): InspectorPrefsFile {
	if (!storage) return emptyPrefs();
	let raw: string | null;
	try {
		raw = storage.getItem(INSPECTOR_PREFS_KEY);
	} catch {
		return emptyPrefs();
	}
	const prefs = parseInspectorPrefs(raw, now);
	if (raw !== null && serializeInspectorPrefs(prefs) !== raw) saveInspectorPrefs(storage, prefs);
	return prefs;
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
	const sessions: Record<string, { open: boolean; tab?: RailTab; sections?: Partial<Record<InspectorSection, false>> }> = {};
	for (const [id, rail] of Object.entries(prefs.sessions)) {
		const collapsed = INSPECTOR_SECTIONS.filter((section) => !rail.sections[section]);
		const entry: (typeof sessions)[string] = { open: rail.open };
		if (rail.tab !== RAIL_TABS[0]) entry.tab = rail.tab;
		if (collapsed.length > 0) {
			entry.sections = {};
			for (const section of collapsed) entry.sections[section] = false;
		}
		sessions[id] = entry;
	}
	return JSON.stringify({
		width: prefs.width,
		...(prefs.openBefore !== undefined ? { openBefore: prefs.openBefore } : {}),
		...(Object.keys(sessions).length > 0 ? { sessions } : {}),
	});
}

function emptyPrefs(): InspectorPrefsFile {
	return { width: INSPECTOR_DEFAULT_WIDTH, sessions: {} };
}

/**
 * `fallbackOpen` covers a legacy record with no open flag. Without an
 * `openBefore` stamp every chat defaults to closed, so a closed record with
 * everything else at its default says nothing and is dropped.
 */
function parseSessions(value: unknown, fallbackOpen: boolean, dropDefaults: boolean): Record<string, SessionRail> {
	if (!value || typeof value !== "object" || Array.isArray(value)) return {};
	const sessions: Record<string, SessionRail> = {};
	for (const [id, entry] of Object.entries(value as Record<string, unknown>)) {
		const rail = parseSession(entry, fallbackOpen);
		if (!id || !rail) continue;
		if (dropDefaults && !rail.open && defaultLook(rail)) continue;
		sessions[id] = rail;
	}
	return sessions;
}

function parseSession(value: unknown, fallbackOpen: boolean): SessionRail | null {
	if (!value || typeof value !== "object" || Array.isArray(value)) return null;
	const obj = value as Record<string, unknown>;
	const sections = defaultSections();
	if (obj.sections && typeof obj.sections === "object" && !Array.isArray(obj.sections)) {
		const flags = obj.sections as Record<string, unknown>;
		for (const section of INSPECTOR_SECTIONS) {
			if (typeof flags[section] === "boolean") sections[section] = flags[section];
		}
	}
	return { open: typeof obj.open === "boolean" ? obj.open : fallbackOpen, tab: RAIL_TABS.find((tab) => tab === obj.tab) ?? RAIL_TABS[0], sections };
}

function remember(prefs: InspectorPrefsFile, chat: RailChat, rail: SessionRail): InspectorPrefsFile {
	const existing = prefs.sessions[chat.id];
	if (rail.open === defaultOpen(prefs, chat) && defaultLook(rail)) {
		if (!existing) return prefs;
		const sessions = { ...prefs.sessions };
		delete sessions[chat.id];
		return { ...prefs, sessions };
	}
	if (existing && sameRail(existing, rail)) return prefs;
	return { ...prefs, sessions: { ...prefs.sessions, [chat.id]: rail } };
}

/** The default view, with every section open. */
function defaultLook(rail: SessionRail): boolean {
	return rail.tab === RAIL_TABS[0] && INSPECTOR_SECTIONS.every((section) => rail.sections[section]);
}

function sameRail(a: SessionRail, b: SessionRail): boolean {
	return a.open === b.open && a.tab === b.tab && INSPECTOR_SECTIONS.every((section) => a.sections[section] === b.sections[section]);
}
