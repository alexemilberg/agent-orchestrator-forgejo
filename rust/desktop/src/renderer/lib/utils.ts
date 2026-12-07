import { clsx, type ClassValue } from "clsx";
import { extendTailwindMerge } from "tailwind-merge";

// Copied from frontend/src/renderer/lib/utils.ts so the copied shadcn
// primitives merge classes the same way.
//
// The renderer's own font-size steps (styles.css @theme --text-*). Without
// them tailwind-merge reads `text-caption` as a text colour and drops it, or
// the colour, whenever both reach the same cn() call.
const twMerge = extendTailwindMerge({
	extend: {
		theme: {
			text: ["label", "body", "glyph-xs", "nano", "glyph", "dialog-title", "micro", "2xs", "caption", "sm-md", "md-sm", "control", "brand", "subtitle", "heading-sm", "heading", "heading-lg"],
		},
	},
});

export function cn(...inputs: ClassValue[]) {
	return twMerge(clsx(inputs));
}
