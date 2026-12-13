// A select drawn as the option menu (DESIGN.md: every Select opens as the
// option menu: its panel, rows and label, anchored under the trigger and sized
// to its entries). The trigger is the settings dropdown chrome from the old
// app (frontend/src/renderer/components/settings/SettingsMenuTrigger.tsx).

import type { ReactNode } from "react";
import { ChevronDown } from "lucide-react";
import { DropdownMenu as DropdownMenuPrimitive } from "radix-ui";

import { cn } from "@/lib/utils";
import { OptionMenu, OptionMenuContent, OptionMenuItem, OptionMenuLabel } from "./option-menu";

export interface SelectOption {
	value: string;
	label: string;
	/** A leading visual: an app's logo, a theme swatch. */
	icon?: ReactNode;
}

const TRIGGER =
	"settings-option-trigger button-raised group/select inline-flex h-7 max-w-full min-w-0 items-center gap-1.5 rounded-(--radius-control) border px-2.5 text-control [--button-color:var(--secondary)] text-secondary-foreground disabled:cursor-not-allowed disabled:opacity-50";

export function Select({
	value,
	options,
	onValueChange,
	label,
	placeholder = "None",
	disabled,
	onOpenIntent,
	className,
}: {
	value: string | null;
	options: readonly SelectOption[];
	onValueChange: (value: string) => void;
	/** Names the control for screen readers, and heads the open list. */
	label: string;
	placeholder?: string;
	disabled?: boolean;
	/** On hover-rest, press or focus of the trigger: read fresh entries before it opens. */
	onOpenIntent?: () => void;
	className?: string;
}) {
	const selected = options.find((o) => o.value === value);
	return (
		<OptionMenu>
			<DropdownMenuPrimitive.Trigger asChild disabled={disabled || options.length === 0}>
				<button
					type="button"
					aria-label={`${label}: ${selected?.label ?? placeholder}`}
					className={cn(TRIGGER, className)}
					onPointerEnter={onOpenIntent}
					onFocus={onOpenIntent}
				>
					{selected?.icon}
					<span className={cn("min-w-0 truncate", !selected && "text-muted-foreground")}>{selected?.label ?? placeholder}</span>
					<ChevronDown aria-hidden className="size-icon-sm shrink-0 group-data-[state=open]/select:rotate-180" />
				</button>
			</DropdownMenuPrimitive.Trigger>
			<OptionMenuContent align="end" className="min-w-(--radix-dropdown-menu-trigger-width)">
				<OptionMenuLabel>{label}</OptionMenuLabel>
				{options.map((option) => (
					<OptionMenuItem key={option.value} radio active={option.value === value} onSelect={() => onValueChange(option.value)} className="text-foreground">
						{option.icon}
						<span className="min-w-0 truncate">{option.label}</span>
					</OptionMenuItem>
				))}
			</OptionMenuContent>
		</OptionMenu>
	);
}
