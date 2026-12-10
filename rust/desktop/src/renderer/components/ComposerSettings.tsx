import { Check, Hand, ListTodo, PencilLine, ShieldAlert, ShieldCheck, type LucideIcon } from "lucide-react";
import type { ModelsResponse, PermissionModeChoice, TurnSettings } from "../../shared/bridge";
import { cn } from "@/lib/utils";
import {
	FALLBACK_PERMISSION_MODES,
	HARNESSES,
	approvalChange,
	approvalChoices,
	defaultResolvesTo,
	modelLabel,
	modelRowLabel,
	offersPlan,
	permissionLabel,
	planChange,
	selectedApproval,
} from "../lib/composer-settings";
import { AgentMark } from "./AgentMark";
import { Button, GHOST_PILL_CLASS } from "./ui/button";
import { OptionMenu, OptionMenuContent, OptionMenuItem, OptionMenuLabel, OptionMenuTrigger, TRIGGER_CLASS } from "./ui/option-menu";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "./ui/tooltip";

// After the main app's chat/TurnSettingsBar and chat/AgentSwitchPicker: the
// agent and model share one picker on the left of the composer (the agent's
// logo and the model name); the permission picker sits on the right beside
// send, with an icon and a caret; plan mode is a switch of its own.

/** The main app's permission icons (TurnSettingsBar `permissionIcon`). */
function permissionIcon(mode: string): LucideIcon {
	if (mode === "bypass-permissions") return ShieldAlert;
	if (mode === "accept-edits") return PencilLine;
	if (mode === "auto") return ShieldCheck;
	return Hand;
}

/** The agent's choices before it has reported its own. */
function permissionModes(catalog: ModelsResponse | null): PermissionModeChoice[] {
	return catalog?.permissionModes.length ? catalog.permissionModes : FALLBACK_PERMISSION_MODES;
}

const RAIL_ITEM_CLASS = cn(
	"flex size-6.5 shrink-0 items-center justify-center rounded-md",
	GHOST_PILL_CLASS,
	"aria-checked:before:inset-0 aria-checked:before:opacity-100 aria-checked:before:bg-interactive-active",
	"focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring",
);

/**
 * The agent and its model. The menu opens with a rail of agents (Claude Code
 * and OpenCode run so far; the others say "Coming later"), then the models. The
 * rail picks the agent only for a chat not started yet (`onHarnessChange`).
 */
export function AgentModelPicker({
	harness = "claude-code",
	onHarnessChange,
	catalog,
	settings,
	onChange,
	disabled = false,
}: {
	harness?: string;
	onHarnessChange?: (harness: string) => void;
	catalog: ModelsResponse | null;
	settings: TurnSettings;
	onChange: (change: TurnSettings) => void;
	disabled?: boolean;
}) {
	const models = catalog?.models ?? [];
	const selected = settings.model ?? models.find((m) => m.default)?.id;
	const agentName = HARNESSES.find((h) => h.id === harness)?.name ?? harness;
	return (
		<OptionMenu>
			<OptionMenuTrigger showCaret={false} aria-label={`Agent and model: ${agentName}, ${modelLabel(models, settings.model)}`} title="Agent and model" disabled={disabled} className={TRIGGER_CLASS}>
				<AgentMark agent={harness} className="size-3.5" />
				<span className="min-w-0 max-w-[28ch] truncate">{modelLabel(models, settings.model)}</span>
			</OptionMenuTrigger>
			<OptionMenuContent align="start" side="top" className="w-64 text-label!">
				<TooltipProvider>
					<div role="radiogroup" aria-label="Agents" className="flex items-center gap-0.5 pb-1">
						{HARNESSES.map((h) => {
							const checked = h.id === harness;
							const reason = h.available ? (onHarnessChange || checked ? undefined : "Starts with the chat") : "Coming later";
							const name = reason ? `${h.name} (${reason})` : h.name;
							return (
								<Tooltip key={h.id}>
									<TooltipTrigger asChild>
										<button
											type="button"
											role="radio"
											aria-checked={checked}
											aria-disabled={reason !== undefined || undefined}
											aria-label={name}
											onClick={() => {
												if (!reason && !checked) onHarnessChange?.(h.id);
											}}
											className={cn(RAIL_ITEM_CLASS, reason !== undefined && !checked && "opacity-40")}
										>
											<AgentMark agent={h.id} className="size-5" />
										</button>
									</TooltipTrigger>
									<TooltipContent side="bottom" sideOffset={4}>
										{name}
									</TooltipContent>
								</Tooltip>
							);
						})}
					</div>
				</TooltipProvider>
				<div className="-mx-(--space-1) border-t border-border" />
				<OptionMenuLabel className="pt-2">{agentName}</OptionMenuLabel>
				{models.length === 0 ? (
					<p className="m-0 px-2 py-1.5 text-xs whitespace-normal text-muted-foreground">The models appear once {agentName} has started in a chat. Until then it uses its default.</p>
				) : (
					<div className="flex max-h-72 flex-col gap-px overflow-y-auto">
						{models.map((m) => {
							const hint = m.default ? defaultResolvesTo(m) : undefined;
							return (
								<OptionMenuItem key={m.id} radio active={m.id === selected} onSelect={() => onChange({ model: m.id })} className="text-xs text-foreground">
									<span className="min-w-0 truncate">{modelRowLabel(m)}</span>
									{hint ? <span className="ml-auto shrink-0 pl-2 text-micro text-muted-foreground/70">{hint}</span> : null}
								</OptionMenuItem>
							);
						})}
					</div>
				)}
			</OptionMenuContent>
		</OptionMenu>
	);
}

/** The approval mode, with plan mode as a switch at the foot of its menu. */
export function PermissionPicker({
	catalog,
	settings,
	onChange,
	disabled = false,
}: {
	catalog: ModelsResponse | null;
	settings: TurnSettings;
	onChange: (change: TurnSettings) => void;
	disabled?: boolean;
}) {
	const all = permissionModes(catalog);
	const rows = approvalChoices(all);
	const current = selectedApproval(settings);
	const currentRow = rows.find((r) => r.approvalMode === current);
	const label = currentRow ? permissionLabel(currentRow) : permissionLabel({ approvalMode: current, planMode: false, name: current });
	const Icon = permissionIcon(current);
	return (
		<OptionMenu>
			<OptionMenuTrigger aria-label={`Permissions: ${label}`} title="Approval policy for the next turn" disabled={disabled} className={cn(TRIGGER_CLASS, "px-2")}>
				{/* Never-ask mode is a standing risk: its shield keeps a warning tint. */}
				<Icon aria-hidden="true" className={cn("size-3.5 shrink-0", Icon === ShieldAlert && "text-warning")} />
				<span className="min-w-0 max-w-[16ch] truncate">{label}</span>
			</OptionMenuTrigger>
			<OptionMenuContent align="end" side="top" className="w-80">
				{rows.map((row) => (
					<PermissionRow key={row.approvalMode} choice={row} active={row.approvalMode === current} onSelect={() => onChange(approvalChange(row.approvalMode))} />
				))}
				{offersPlan(all) ? (
					<>
						<div className="-mx-(--space-1) my-1 border-t border-border" />
						<OptionMenuItem
							onSelect={() => onChange(planChange(settings, !settings.planMode))}
							role="menuitemcheckbox"
							aria-checked={Boolean(settings.planMode)}
							className="justify-between gap-4 px-3 py-2 text-xs text-foreground"
						>
							<span className="flex items-center gap-3">
								<ListTodo aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
								Plan mode
							</span>
							<SwitchLook on={Boolean(settings.planMode)} />
						</OptionMenuItem>
					</>
				) : null}
			</OptionMenuContent>
		</OptionMenu>
	);
}

/** One approval mode: what it is called, what it lets the agent do, and whether it is on. */
function PermissionRow({ choice, active, onSelect }: { choice: PermissionModeChoice; active: boolean; onSelect: () => void }) {
	const Icon = permissionIcon(choice.approvalMode);
	const unrestricted = choice.approvalMode === "bypass-permissions";
	return (
		<OptionMenuItem active={active} radio onSelect={onSelect} className="items-start gap-3 whitespace-normal">
			<Icon aria-hidden="true" className={cn("size-4 shrink-0", unrestricted ? "text-warning" : "text-muted-foreground")} />
			<span className="flex min-w-0 flex-1 flex-col gap-0.5">
				<span className={cn("text-xs", unrestricted ? "text-warning" : "text-foreground")}>{permissionLabel(choice)}</span>
				{choice.description ? (
					<span className={cn("text-caption leading-snug", unrestricted ? "text-warning/80" : "text-muted-foreground")}>{choice.description}</span>
				) : null}
			</span>
			{active ? <Check aria-hidden="true" className="mt-0.5 size-3.5 shrink-0 text-foreground" /> : null}
		</OptionMenuItem>
	);
}

/** A switch's look inside a menu row (the row itself is the control). */
function SwitchLook({ on }: { on: boolean }) {
	return (
		<span aria-hidden="true" className={cn("relative inline-flex h-4 w-7 shrink-0 rounded-full transition-colors", on ? "bg-primary" : "bg-foreground/20")}>
			<span className={cn("absolute top-0.5 size-3 rounded-full bg-background transition-[left]", on ? "left-3.5" : "left-0.5")} />
		</span>
	);
}

/** While plan mode is on: a pressed "Plan" pill beside the permission picker; a click turns it off. */
export function PlanPill({ settings, onChange, disabled = false }: { settings: TurnSettings; onChange: (change: TurnSettings) => void; disabled?: boolean }) {
	if (!settings.planMode) return null;
	return (
		<Button
			type="button"
			variant="quiet"
			size="sm"
			aria-pressed
			disabled={disabled}
			onClick={() => onChange(planChange(settings, false))}
			aria-label="Plan mode is on. Turn it off"
			title="Plan mode is on. Click to turn it off"
			className="rounded-lg"
		>
			<ListTodo aria-hidden="true" className="size-3.5 shrink-0" />
			<span>Plan</span>
		</Button>
	);
}
