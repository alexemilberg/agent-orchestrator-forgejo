import type { ChatModel, ConversationUsage, PermissionModeChoice, TurnSettings } from "../../shared/bridge";
import type { StartSettings } from "./api";

/** Agents a chat can run. Only Claude Code runs in the Rust daemon so far. */
export interface Harness {
	id: string;
	name: string;
	available: boolean;
}

export const HARNESSES: Harness[] = [
	{ id: "claude-code", name: "Claude Code", available: true },
	{ id: "codex", name: "Codex", available: false },
	{ id: "opencode", name: "OpenCode", available: false },
];

/** The permission choices to show before the agent has reported its own. */
export const FALLBACK_PERMISSION_MODES: PermissionModeChoice[] = [
	{ approvalMode: "default", planMode: false, name: "Manual", description: "Asks before edits and commands" },
	{ approvalMode: "accept-edits", planMode: false, name: "Accept Edits", description: "File edits apply without asking" },
	{ approvalMode: "default", planMode: true, name: "Plan Mode", description: "Plans without making changes" },
	{ approvalMode: "bypass-permissions", planMode: false, name: "Bypass Permissions", description: "Never asks before acting" },
];

/**
 * A permission choice's label, in sentence case (DESIGN.md). Claude Code
 * calls its default "Manual"; the main app says what it does instead.
 */
export function permissionLabel(choice: Pick<PermissionModeChoice, "approvalMode" | "planMode" | "name">): string {
	if (!choice.planMode && choice.approvalMode === "default") return "Ask for approval";
	const name = choice.name.trim();
	return name ? name.charAt(0).toUpperCase() + name.slice(1).toLowerCase() : choice.approvalMode;
}

/** A stable key for a choice, for radio values. */
export function permissionKey(choice: Pick<PermissionModeChoice, "approvalMode" | "planMode">): string {
	return choice.planMode ? "plan" : choice.approvalMode;
}

/** The key of what `settings` selects (no approval mode is the agent's default). */
export function selectedPermissionKey(settings: TurnSettings): string {
	return settings.planMode ? "plan" : (settings.approvalMode ?? "default");
}

/** The settings change for picking a permission choice. */
export function permissionChange(choice: PermissionModeChoice): TurnSettings {
	return { approvalMode: choice.approvalMode, planMode: choice.planMode };
}

/** The model picker's label: the model's name, else its id, else the default. */
export function modelLabel(models: ChatModel[], selected: string | undefined): string {
	if (!selected) return models.find((m) => m.default)?.displayName ?? "Default model";
	return models.find((m) => m.id === selected)?.displayName ?? selected;
}

/** What a new chat sends from the picker's settings (the spawn request's names). */
export function startSettings(settings: TurnSettings): StartSettings {
	const out: StartSettings = {};
	if (settings.model) out.model = settings.model;
	if (settings.approvalMode) out.permissionMode = settings.approvalMode;
	if (settings.planMode) out.planMode = true;
	return out;
}

/**
 * Where the context ring changes colour, as in the main app's ContextMeter:
 * from 70% a large task may not fit, from 90% the next turn is at risk.
 */
export const CONTEXT_WARN = 0.7;
export const CONTEXT_CRITICAL = 0.9;

export type ContextSeverity = "normal" | "warn" | "critical";

export interface ContextReading {
	/** 0..1, clamped: an agent reporting slightly over its window reads as full. */
	fraction: number;
	percent: number;
	severity: ContextSeverity;
}

/** How full the context is; null when there is nothing to show yet. */
export function contextReading(usage: ConversationUsage | null | undefined): ContextReading | null {
	if (!usage || usage.contextWindow <= 0) return null;
	const fraction = Math.min(1, Math.max(0, usage.contextUsed / usage.contextWindow));
	const severity: ContextSeverity = fraction >= CONTEXT_CRITICAL ? "critical" : fraction >= CONTEXT_WARN ? "warn" : "normal";
	return { fraction, percent: Math.round(fraction * 100), severity };
}

/** A token count for a glance: 950, 12k, 1.2M. */
export function formatTokens(n: number): string {
	if (n < 1000) return String(Math.max(0, Math.round(n)));
	if (n < 1_000_000) {
		const k = n / 1000;
		return `${k < 10 ? Number(k.toFixed(1)) : Math.round(k)}k`;
	}
	const m = n / 1_000_000;
	return `${m < 10 ? Number(m.toFixed(1)) : Math.round(m)}M`;
}
