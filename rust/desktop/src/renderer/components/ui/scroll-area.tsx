// shadcn ScrollArea on Radix, adapted: the bar is an overlay that takes no
// width, shows while the pointer is over the area and fades out after it
// leaves. Its thumb matches the native bars in styles.css (4px, rounded,
// --color-scrollbar-board, firmer under the pointer).
//
// The viewport is the element that scrolls: pass `viewportRef` and
// `onViewportScroll` where a caller reads or sets its scroll position. Radix
// wraps the children in a `display: table` box so it can measure them; here it
// is a block instead, so rows that truncate still shrink to the area's width
// (only vertical scrolling is offered).

import type * as React from "react";
import { ScrollArea as ScrollAreaPrimitive } from "radix-ui";

import { cn } from "@/lib/utils";

type ScrollAreaProps = React.ComponentProps<typeof ScrollAreaPrimitive.Root> & {
	viewportRef?: React.Ref<HTMLDivElement>;
	onViewportScroll?: React.UIEventHandler<HTMLDivElement>;
	viewportClassName?: string;
};

function ScrollArea({ className, children, viewportRef, onViewportScroll, viewportClassName, scrollHideDelay = 600, ...props }: ScrollAreaProps) {
	return (
		<ScrollAreaPrimitive.Root data-slot="scroll-area" scrollHideDelay={scrollHideDelay} className={cn("relative overflow-hidden", className)} {...props}>
			<ScrollAreaPrimitive.Viewport
				ref={viewportRef}
				onScroll={onViewportScroll}
				data-slot="scroll-area-viewport"
				disableImplicitContentElement
				className={cn("size-full rounded-[inherit] outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset", viewportClassName)}
			>
				<ScrollAreaPrimitive.Content style={{ display: "block" }}>{children}</ScrollAreaPrimitive.Content>
			</ScrollAreaPrimitive.Viewport>
			<ScrollBar />
		</ScrollAreaPrimitive.Root>
	);
}

function ScrollBar({ className, ...props }: React.ComponentProps<typeof ScrollAreaPrimitive.Scrollbar>) {
	return (
		<ScrollAreaPrimitive.Scrollbar
			data-slot="scroll-area-scrollbar"
			orientation="vertical"
			// Kept mounted so hiding fades instead of popping out.
			forceMount
			className={cn(
				"z-10 flex h-full w-2 touch-none p-0.5 select-none",
				"transition-opacity duration-fast ease-out motion-reduce:transition-none",
				"data-[state=hidden]:pointer-events-none data-[state=hidden]:opacity-0",
				// With nothing to scroll there is no thumb; the empty bar lets clicks through.
				"[&:not(:has([data-slot=scroll-area-thumb]))]:pointer-events-none",
				className,
			)}
			{...props}
		>
			<ScrollAreaPrimitive.Thumb
				data-slot="scroll-area-thumb"
				className="relative min-h-6 flex-1 rounded-full bg-(--color-scrollbar-board) transition-colors duration-fast ease-out hover:bg-(--color-scrollbar-board-hover) active:bg-(--color-scrollbar-board-hover)"
			/>
		</ScrollAreaPrimitive.Scrollbar>
	);
}

export { ScrollArea, ScrollBar };
