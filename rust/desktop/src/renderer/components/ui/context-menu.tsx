// Trimmed from frontend/src/renderer/components/ui/context-menu.tsx and its
// menu-styles.ts: the right-click menu on the main app's action-menu surface.
// Without submenus, labels, shortcuts and the focus-return helper.

import { ContextMenu as ContextMenuPrimitive } from "radix-ui";
import { cn } from "@/lib/utils";

const actionMenuContentClass =
	"z-overlay min-w-[10rem] overflow-hidden rounded-lg border border-(--color-border-overlay) bg-overlay p-1 shadow-(--shadow-popover) text-popover-foreground flex flex-col gap-px";

const actionMenuItemClass =
	"relative flex cursor-default select-none items-center gap-2.5 rounded-md px-2 py-1.5 text-control outline-none text-muted-foreground focus:bg-interactive-hover focus:text-foreground data-[disabled]:pointer-events-none data-[disabled]:opacity-50 [&_svg]:size-icon-lg [&_svg]:shrink-0 [&_svg]:text-muted-foreground focus:[&_svg]:text-foreground";

/** Red text and icon for an item that ends or removes something, kept red on focus. */
export const actionMenuDestructiveItemClass =
	"text-destructive focus:text-destructive [&_svg]:text-destructive focus:[&_svg]:text-destructive";

export const ContextMenu = ContextMenuPrimitive.Root;
export const ContextMenuTrigger = ContextMenuPrimitive.Trigger;

export function ContextMenuContent({ className, onContextMenu, ...props }: React.ComponentProps<typeof ContextMenuPrimitive.Content>) {
	return (
		<ContextMenuPrimitive.Portal>
			<ContextMenuPrimitive.Content
				onContextMenu={(event) => {
					onContextMenu?.(event);
					// Portals bubble React events up the component tree, so a right-click on
					// this menu would otherwise open the menu of a trigger that contains it.
					event.stopPropagation();
				}}
				className={cn(
					actionMenuContentClass,
					"origin-(--radix-context-menu-content-transform-origin)",
					"data-[state=open]:animate-popover-in data-[state=closed]:animate-popover-out",
					className,
				)}
				{...props}
			/>
		</ContextMenuPrimitive.Portal>
	);
}

export function ContextMenuItem({ className, ...props }: React.ComponentProps<typeof ContextMenuPrimitive.Item>) {
	return <ContextMenuPrimitive.Item className={cn(actionMenuItemClass, className)} {...props} />;
}

export function ContextMenuSeparator({ className, ...props }: React.ComponentProps<typeof ContextMenuPrimitive.Separator>) {
	return <ContextMenuPrimitive.Separator className={cn("-mx-1 my-1 h-px bg-border", className)} {...props} />;
}
