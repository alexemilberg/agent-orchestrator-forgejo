// Trimmed from frontend/src/renderer/components/ui/option-menu.tsx: the menu
// the main app's composer pickers use. Same panel (`settings-menu-surface`),
// rows and ghost trigger; without the steady-height helper and the
// outside-click shield.

import { forwardRef, type ButtonHTMLAttributes } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { DropdownMenu as DropdownMenuPrimitive } from "radix-ui";

import { cn } from "@/lib/utils";
import { GHOST_PILL_CLASS } from "./button";

export const OPTION_MENU_ROW =
	"relative isolate flex min-w-0 cursor-default items-center gap-2.5 rounded-none px-2 py-1.5 text-control text-muted-foreground outline-none whitespace-nowrap transition-none! before:pointer-events-none before:absolute before:inset-0 before:-z-10 before:rounded-md focus:before:bg-interactive-hover focus:text-foreground data-highlighted:before:bg-interactive-hover data-highlighted:text-foreground data-[active=true]:before:bg-interactive-hover data-[active=true]:text-foreground data-[disabled]:opacity-50";

const OPTION_MENU_LABEL = "px-2 py-1.5 text-micro tracking-wide text-passive";

const MENU_GHOST_TRIGGER_CHROME = cn(
	"inline-flex items-center max-w-full min-w-0 border-0 text-foreground motion-reduce:transition-none disabled:cursor-not-allowed disabled:opacity-50",
	GHOST_PILL_CLASS,
);

/**
 * The composer's picker trigger (the main app's `TRIGGER_CLASS`): a 28px ghost
 * pill with 13px text, muted until hovered or open.
 */
export const TRIGGER_CLASS = cn(
	"h-7 gap-1 bg-transparent rounded-lg px-3 text-[length:var(--font-size-base)]! leading-4 text-muted-foreground hover:text-foreground data-[state=open]:text-foreground",
	GHOST_PILL_CLASS,
);

/** Not modal: one click on the composer both closes the menu and focuses it. */
export function OptionMenu({ modal, ...props }: React.ComponentProps<typeof DropdownMenuPrimitive.Root>) {
	return <DropdownMenuPrimitive.Root modal={modal ?? false} {...props} />;
}

export const OptionMenuTrigger = forwardRef<HTMLButtonElement, ButtonHTMLAttributes<HTMLButtonElement> & { showCaret?: boolean }>(
	function OptionMenuTrigger({ className, children, showCaret = true, ...props }, ref) {
		return (
			<DropdownMenuPrimitive.Trigger asChild>
				<button ref={ref} type="button" className={cn("group/option-menu-trigger", MENU_GHOST_TRIGGER_CHROME, className)} {...props}>
					{children}
					{showCaret ? <ChevronDown className="size-icon-sm shrink-0 group-data-[state=open]/option-menu-trigger:rotate-180" aria-hidden="true" /> : null}
				</button>
			</DropdownMenuPrimitive.Trigger>
		);
	},
);

export function OptionMenuContent({ className, sideOffset = 6, ...props }: React.ComponentProps<typeof DropdownMenuPrimitive.Content>) {
	return (
		<DropdownMenuPrimitive.Portal>
			<DropdownMenuPrimitive.Content
				sideOffset={sideOffset}
				collisionPadding={16}
				className={cn(
					"z-overlay settings-menu-surface text-xs!",
					"origin-(--radix-dropdown-menu-content-transform-origin) data-[state=open]:animate-popover-in data-[state=closed]:animate-popover-out",
					className,
				)}
				{...props}
			/>
		</DropdownMenuPrimitive.Portal>
	);
}

export function OptionMenuLabel({ className, ...props }: React.ComponentProps<typeof DropdownMenuPrimitive.Label>) {
	return <DropdownMenuPrimitive.Label className={cn(OPTION_MENU_LABEL, className)} {...props} />;
}

/** A hairline between groups of rows, inset like the rows. */
export function OptionMenuSeparator({ className, ...props }: React.ComponentProps<typeof DropdownMenuPrimitive.Separator>) {
	return <DropdownMenuPrimitive.Separator className={cn("mx-2 my-1 h-px bg-border", className)} {...props} />;
}

/** A row; `radio` makes it a radio choice, `active` the chosen one (highlighted). */
export function OptionMenuItem({
	className,
	active,
	radio,
	...props
}: React.ComponentProps<typeof DropdownMenuPrimitive.Item> & { active?: boolean; radio?: boolean }) {
	return (
		<DropdownMenuPrimitive.Item
			{...(radio === undefined ? {} : { role: "menuitemradio" as const, "aria-checked": active })}
			data-active={active || undefined}
			className={cn(OPTION_MENU_ROW, className)}
			{...props}
		/>
	);
}

export const OptionMenuSub = DropdownMenuPrimitive.Sub;

/** A row that opens a submenu; its chevron takes the label's colour. */
export function OptionMenuSubTrigger({ className, children, ...props }: React.ComponentProps<typeof DropdownMenuPrimitive.SubTrigger>) {
	return (
		<DropdownMenuPrimitive.SubTrigger className={cn(OPTION_MENU_ROW, "data-[state=open]:before:bg-interactive-hover data-[state=open]:text-foreground", className)} {...props}>
			{children}
			<ChevronRight aria-hidden className="ml-auto size-icon-sm shrink-0" />
		</DropdownMenuPrimitive.SubTrigger>
	);
}

export function OptionMenuSubContent({ className, sideOffset = 4, ...props }: React.ComponentProps<typeof DropdownMenuPrimitive.SubContent>) {
	return (
		<DropdownMenuPrimitive.Portal>
			<DropdownMenuPrimitive.SubContent
				sideOffset={sideOffset}
				collisionPadding={16}
				className={cn(
					"z-overlay settings-menu-surface text-xs!",
					"origin-(--radix-dropdown-menu-content-transform-origin) data-[state=open]:animate-popover-in data-[state=closed]:animate-popover-out",
					className,
				)}
				{...props}
			/>
		</DropdownMenuPrimitive.Portal>
	);
}
