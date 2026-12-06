import { Bot, ChevronDown, Cpu, FilePen, NotebookPen, Shield, ShieldAlert, ShieldCheck, type LucideIcon } from "lucide-react";
import type { ReactNode } from "react";
import type { ModelsResponse, PermissionModeChoice, TurnSettings } from "../../shared/bridge";
import {
	FALLBACK_PERMISSION_MODES,
	HARNESSES,
	modelLabel,
	permissionChange,
	permissionKey,
	permissionLabel,
	selectedPermissionKey,
} from "../lib/composer-settings";
import { Button } from "./ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuTrigger } from "./ui/dropdown-menu";

const PERMISSION_ICON: Record<string, LucideIcon> = {
	default: Shield,
	"accept-edits": FilePen,
	plan: NotebookPen,
	auto: ShieldCheck,
	"bypass-permissions": ShieldAlert,
};

/**
 * The composer's pickers, left of the send button: the agent (only for a new
 * chat), its model and its permission mode. Choices come from what the agent
 * last reported (`catalog`); before it ever ran, models are unknown and the
 * usual permission modes are offered.
 */
export function ComposerSettings({
	harness,
	onHarnessChange,
	catalog,
	settings,
	onChange,
	disabled = false,
}: {
	/** With `onHarnessChange`, shows the agent picker (a chat not started yet). */
	harness?: string;
	onHarnessChange?: (harness: string) => void;
	catalog: ModelsResponse | null;
	settings: TurnSettings;
	onChange: (change: TurnSettings) => void;
	disabled?: boolean;
}) {
	const models = catalog?.models ?? [];
	const modes = catalog?.permissionModes.length ? catalog.permissionModes : FALLBACK_PERMISSION_MODES;
	const modeKey = selectedPermissionKey(settings);
	const mode = modes.find((m) => permissionKey(m) === modeKey);
	const ModeIcon = PERMISSION_ICON[modeKey] ?? Shield;
	const harnessName = HARNESSES.find((h) => h.id === harness)?.name ?? "Claude Code";

	return (
		<div className="flex min-w-0 flex-wrap items-center gap-0.5">
			{onHarnessChange ? (
				<Picker icon={Bot} label={harnessName} title="Agent" disabled={disabled}>
					<DropdownMenuLabel>Agent</DropdownMenuLabel>
					<DropdownMenuRadioGroup value={harness ?? "claude-code"} onValueChange={onHarnessChange}>
						{HARNESSES.map((h) => (
							<DropdownMenuRadioItem key={h.id} value={h.id} disabled={!h.available} description={h.available ? undefined : "Coming later"}>
								{h.name}
							</DropdownMenuRadioItem>
						))}
					</DropdownMenuRadioGroup>
				</Picker>
			) : null}

			<Picker icon={Cpu} label={modelLabel(models, settings.model)} title="Model" disabled={disabled}>
				<DropdownMenuLabel>Model</DropdownMenuLabel>
				{models.length === 0 ? (
					<p className="m-0 max-w-64 px-2 py-1.5 text-caption text-passive">The models appear once Claude Code has started in a chat. Until then it uses its default.</p>
				) : (
					<DropdownMenuRadioGroup value={settings.model ?? models.find((m) => m.default)?.id ?? ""} onValueChange={(model) => onChange({ model })}>
						{models.map((m) => (
							<DropdownMenuRadioItem key={m.id} value={m.id} description={m.description}>
								{m.displayName}
							</DropdownMenuRadioItem>
						))}
					</DropdownMenuRadioGroup>
				)}
			</Picker>

			<Picker icon={ModeIcon} label={mode ? permissionLabel(mode) : permissionLabel({ approvalMode: settings.approvalMode ?? "default", planMode: Boolean(settings.planMode), name: settings.approvalMode ?? "" })} title="Permissions" disabled={disabled} tone={modeKey === "bypass-permissions" ? "danger" : undefined}>
				<DropdownMenuLabel>Permissions</DropdownMenuLabel>
				<DropdownMenuRadioGroup
					value={modeKey}
					onValueChange={(key) => {
						const choice = modes.find((m: PermissionModeChoice) => permissionKey(m) === key);
						if (choice) onChange(permissionChange(choice));
					}}
				>
					{modes.map((m) => (
						<DropdownMenuRadioItem key={permissionKey(m)} value={permissionKey(m)} description={m.description}>
							{permissionLabel(m)}
						</DropdownMenuRadioItem>
					))}
				</DropdownMenuRadioGroup>
			</Picker>
		</div>
	);
}

function Picker({
	icon: Icon,
	label,
	title,
	disabled,
	tone,
	children,
}: {
	icon: LucideIcon;
	label: string;
	title: string;
	disabled: boolean;
	tone?: "danger";
	children: ReactNode;
}) {
	return (
		<DropdownMenu>
			<DropdownMenuTrigger asChild disabled={disabled}>
				<Button
					type="button"
					variant="quiet"
					size="xs"
					aria-label={`${title}: ${label}`}
					title={title}
					className={tone === "danger" ? "max-w-48 text-destructive hover:text-destructive" : "max-w-48"}
				>
					<Icon aria-hidden="true" className="size-3.5" />
					<span className="truncate">{label}</span>
					<ChevronDown aria-hidden="true" className="size-3 opacity-60" />
				</Button>
			</DropdownMenuTrigger>
			<DropdownMenuContent side="top">{children}</DropdownMenuContent>
		</DropdownMenu>
	);
}
