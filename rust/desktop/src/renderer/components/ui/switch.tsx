// shadcn Switch over Radix, drawn like the composer's plan-mode switch
// (ComposerSettings' SwitchLook): an inset track and a sliding thumb, with
// background-only press feedback and no slide under reduced motion
// (DESIGN.md, Inputs).

import * as React from "react";
import { Switch as SwitchPrimitive } from "radix-ui";
import { cn } from "@/lib/utils";

export const Switch = React.forwardRef<React.ComponentRef<typeof SwitchPrimitive.Root>, React.ComponentPropsWithoutRef<typeof SwitchPrimitive.Root>>(
	({ className, ...props }, ref) => (
		<SwitchPrimitive.Root
			ref={ref}
			data-slot="switch"
			className={cn(
				"peer relative inline-flex h-4 w-7 shrink-0 cursor-pointer items-center rounded-full bg-foreground/20 shadow-[inset_0_1px_2px_rgb(0_0_0/0.15)] outline-none transition-colors duration-moderate ease-out",
				"focus-visible:ring-2 focus-visible:ring-ring data-[state=checked]:bg-primary active:bg-foreground/30 data-[state=checked]:active:bg-primary/85",
				"disabled:cursor-not-allowed disabled:opacity-50 motion-reduce:transition-none",
				className,
			)}
			{...props}
		>
			<SwitchPrimitive.Thumb
				data-slot="switch-thumb"
				className="pointer-events-none block size-3 translate-x-0.5 rounded-full bg-background shadow-sm transition-transform duration-moderate ease-out data-[state=checked]:translate-x-3.5 motion-reduce:transition-none"
			/>
		</SwitchPrimitive.Root>
	),
);

Switch.displayName = "Switch";
