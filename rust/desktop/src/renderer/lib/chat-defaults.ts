/**
 * The conversation mode a new chat starts in: an approval mode and whether
 * plan mode is on. Set in Settings → Chats, stored in localStorage (every
 * window shares it) and applied by the new-chat composer, where a pick still
 * changes it for that one chat.
 *
 * Agents differ in what they offer (Grok has no plan mode, Auto depends on the
 * agent and account), so the default is fitted to the agent's own choices: a
 * part it does not offer falls back to the agent's default.
 */
import { useSyncExternalStore } from "react";
import type { PermissionModeChoice, TurnSettings } from "../../shared/bridge";
import { FALLBACK_PERMISSION_MODES, approvalChoices, offersPlan } from "./composer-settings";

export const CHAT_DEFAULTS_KEY = "orc.chat-defaults";

export interface ChatDefaults {
	/** `default`, `accept-edits`, `auto` or `bypass-permissions`. */
	approvalMode: string;
	planMode: boolean;
}

export const APPROVAL_MODES = ["default", "accept-edits", "auto", "bypass-permissions"] as const;

export const BUILT_IN_DEFAULTS: ChatDefaults = { approvalMode: "default", planMode: false };

type ReadStorage = Pick<Storage, "getItem">;

export function parseChatDefaults(raw: string | null): ChatDefaults {
	if (!raw) return BUILT_IN_DEFAULTS;
	let stored: unknown;
	try {
		stored = JSON.parse(raw);
	} catch {
		return BUILT_IN_DEFAULTS;
	}
	if (!stored || typeof stored !== "object" || Array.isArray(stored)) return BUILT_IN_DEFAULTS;
	const obj = stored as Record<string, unknown>;
	const approvalMode = typeof obj.approvalMode === "string" && (APPROVAL_MODES as readonly string[]).includes(obj.approvalMode) ? obj.approvalMode : BUILT_IN_DEFAULTS.approvalMode;
	return { approvalMode, planMode: obj.planMode === true };
}

/**
 * The settings a new chat starts with for this agent: the defaults, less what
 * the agent does not offer, judged on the list the composer's picker shows
 * (its fallback when the agent reports none). Before the catalog has loaded
 * (`null`) nothing is applied, so a chat never starts in a mode the agent
 * refuses.
 */
export function fitDefaults(defaults: ChatDefaults, reported: PermissionModeChoice[] | null | undefined): TurnSettings {
	if (!reported) return {};
	const choices = reported.length > 0 ? reported : FALLBACK_PERMISSION_MODES;
	const out: TurnSettings = {};
	if (defaults.approvalMode !== "default" && approvalChoices(choices).some((c) => c.approvalMode === defaults.approvalMode)) {
		out.approvalMode = defaults.approvalMode;
	}
	if (defaults.planMode && offersPlan(choices)) out.planMode = true;
	return out;
}

function storage(): Storage | null {
	try {
		return typeof window === "undefined" ? null : window.localStorage;
	} catch {
		return null;
	}
}

export function readChatDefaults(store: ReadStorage | null = storage()): ChatDefaults {
	try {
		return parseChatDefaults(store?.getItem(CHAT_DEFAULTS_KEY) ?? null);
	} catch {
		return BUILT_IN_DEFAULTS;
	}
}

let current: ChatDefaults | null = null;
const listeners = new Set<() => void>();

function snapshot(): ChatDefaults {
	current ??= readChatDefaults();
	return current;
}

function notify(next: ChatDefaults): void {
	current = next;
	for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
	if (listeners.size === 0 && typeof window !== "undefined") window.addEventListener("storage", onStorage);
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
		if (listeners.size > 0) return;
		if (typeof window !== "undefined") window.removeEventListener("storage", onStorage);
		// Unwatched, the cache can go stale (another window may change it): read afresh next time.
		current = null;
	};
}

// A change made in another window.
function onStorage(event: StorageEvent): void {
	if (event.key === CHAT_DEFAULTS_KEY) notify(readChatDefaults());
}

export function setChatDefaults(change: Partial<ChatDefaults>): void {
	// Merged into what is stored now, not the cache, so another window's change to the other field survives.
	const next = { ...(storage() ? readChatDefaults() : snapshot()), ...change };
	try {
		storage()?.setItem(CHAT_DEFAULTS_KEY, JSON.stringify(next));
	} catch {
		// Storage can be unavailable; the choice then lasts until the page reloads.
	}
	notify(next);
}

/** The current defaults; re-renders when they change in any window. */
export function useChatDefaults(): ChatDefaults {
	return useSyncExternalStore(subscribe, snapshot);
}
