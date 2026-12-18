import * as React from "react";
import { cn } from "@/lib/utils";

/**
 * A pressable row, tile or card (DESIGN.md: rows, cards and disclosure
 * toggles use `Pressable`, actions use `Button`). Unstyled beyond focus and
 * disabled handling; the caller lays it out.
 */
export const Pressable = React.forwardRef<HTMLButtonElement, React.ButtonHTMLAttributes<HTMLButtonElement>>(({ className, type = "button", ...props }, ref) => (
	<button
		ref={ref}
		type={type}
		data-slot="pressable"
		className={cn("text-left outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-50", className)}
		{...props}
	/>
));

Pressable.displayName = "Pressable";
