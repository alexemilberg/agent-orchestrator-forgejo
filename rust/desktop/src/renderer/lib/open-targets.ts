import { useEffect, useSyncExternalStore } from "react";
import type { OpenTargets } from "../../shared/open-in";
import { getBridge } from "../bridge";

// The installed apps a worktree can open in, shared by every chat's "Open in"
// button and Settings: the main process scans for them once and keeps the
// result briefly, so asking again is cheap.
let targets: OpenTargets | null = null;
let loading: Promise<void> | null = null;
const listeners = new Set<() => void>();

export function getOpenTargets(): OpenTargets | null {
	return targets;
}

export function setOpenTargets(next: OpenTargets): void {
	targets = next;
	listeners.forEach((l) => l());
}

/** Asks the main process again; call on approach so an app installed since shows. */
export function loadOpenTargets(): Promise<void> {
	loading ??= getBridge()
		.getOpenTargets()
		.then(setOpenTargets, () => {})
		.finally(() => {
			loading = null;
		});
	return loading;
}

export function useOpenTargets(): OpenTargets | null {
	const state = useSyncExternalStore(
		(listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		() => targets,
	);
	useEffect(() => {
		if (!targets) void loadOpenTargets();
	}, []);
	return state;
}

/**
 * Saves one of the "Open in" choices, showing it at once and putting the old
 * value back if the main process refuses. Resolves to an error message, or null.
 */
async function choose(change: Partial<Pick<OpenTargets, "preferredId" | "terminalId">>, save: () => Promise<{ ok: true } | { ok: false; message: string }>): Promise<string | null> {
	const previous = targets;
	if (targets) setOpenTargets({ ...targets, ...change });
	try {
		const res = await save();
		if (res.ok) return null;
		if (previous) setOpenTargets(previous);
		return res.message;
	} catch (error) {
		if (previous) setOpenTargets(previous);
		return error instanceof Error ? error.message : String(error);
	}
}

/** The terminal Neovim and other terminal editors open in. */
export function chooseOpenInTerminal(terminalId: string): Promise<string | null> {
	return choose({ terminalId }, () => getBridge().setOpenInTerminal(terminalId));
}

/** The app the "Open in" button opens without its menu. */
export function chooseOpenInDefault(targetId: string): Promise<string | null> {
	return choose({ preferredId: targetId }, () => getBridge().setOpenInDefault(targetId));
}
