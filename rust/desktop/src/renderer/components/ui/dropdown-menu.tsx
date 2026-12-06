// A small shadcn-style DropdownMenu on Radix, styled with the main app's
// action-menu recipe (frontend/src/renderer/components/ui/menu-styles.ts),
// without its focus-return and shield helpers. Only the parts the composer's
// pickers use: radio choices with an optional description, labels and
// separators.

import type * as React from "react";
import { Check } from "lucide-react";
import { DropdownMenu as MenuPrimitive } from "radix-ui";

import { cn } from "@/lib/utils";

const CONTENT =
	"z-overlay flex min-w-[12rem] flex-col gap-px overflow-hidden rounded-lg border border-(--color-border-overlay) bg-overlay p-1 text-popover-foreground shadow-(--shadow-popover)";
const ITEM =
	"relative flex cursor-default items-start gap-2.5 rounded-md px-2 py-1.5 text-control text-muted-foreground outline-none select-none focus:bg-interactive-hover focus:text-foreground data-[disabled]:pointer-events-none data-[disabled]:opacity-50";

const DropdownMenu = MenuPrimitive.Root;
const DropdownMenuTrigger = MenuPrimitive.Trigger;
const DropdownMenuRadioGroup = MenuPrimitive.RadioGroup;

function DropdownMenuContent({ className, sideOffset = 6, align = "start", ...props }: React.ComponentProps<typeof MenuPrimitive.Content>) {
	return (
		<MenuPrimitive.Portal>
			<MenuPrimitive.Content data-slot="dropdown-menu-content" sideOffset={sideOffset} align={align} className={cn(CONTENT, className)} {...props} />
		</MenuPrimitive.Portal>
	);
}

/** A radio choice: its label, a quieter description under it, a check when chosen. */
function DropdownMenuRadioItem({
	className,
	children,
	description,
	...props
}: React.ComponentProps<typeof MenuPrimitive.RadioItem> & { description?: string }) {
	return (
		<MenuPrimitive.RadioItem data-slot="dropdown-menu-radio-item" className={cn(ITEM, "pr-8", className)} {...props}>
			<span className="flex min-w-0 flex-col gap-0.5">
				<span className="truncate">{children}</span>
				{description ? <span className="text-caption text-passive">{description}</span> : null}
			</span>
			<MenuPrimitive.ItemIndicator className="absolute top-2 right-2 flex">
				<Check aria-hidden="true" className="size-3.5 text-foreground" />
			</MenuPrimitive.ItemIndicator>
		</MenuPrimitive.RadioItem>
	);
}

function DropdownMenuLabel({ className, ...props }: React.ComponentProps<typeof MenuPrimitive.Label>) {
	return <MenuPrimitive.Label data-slot="dropdown-menu-label" className={cn("px-2 py-1.5 text-micro tracking-wide text-passive", className)} {...props} />;
}

function DropdownMenuSeparator({ className, ...props }: React.ComponentProps<typeof MenuPrimitive.Separator>) {
	return <MenuPrimitive.Separator data-slot="dropdown-menu-separator" className={cn("-mx-1 my-1 h-px bg-border", className)} {...props} />;
}

export { DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger };
