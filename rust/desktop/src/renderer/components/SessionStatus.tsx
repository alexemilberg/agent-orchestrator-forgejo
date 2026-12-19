import { Check, LoaderCircle } from "lucide-react";
import { cn } from "@/lib/utils";
import type { SessionView } from "../../shared/bridge";

/**
 * One fixed status slot (DESIGN.md, status glyph rules): a blue spinner
 * while working, an amber question mark while it waits on the user, a muted
 * dot when idle, a muted check once marked done, a hollow ring once it has stopped. Shape and color both
 * carry the meaning; the label is for assistive technology and tooltips.
 */
export function SessionGlyph({ session, className }: { session: Pick<SessionView, "status" | "displayStatus">; className?: string }) {
	const label = statusText(session);
	switch (session.status) {
		case "working":
			return (
				<LoaderCircle
					role="img"
					aria-label={label}
					size={12}
					className={cn("shrink-0 animate-spin text-status-working motion-reduce:animate-none", className)}
				/>
			);
		case "needs_input":
			return (
				<span role="img" aria-label={label} className={cn("inline-flex w-3 shrink-0 justify-center text-caption leading-none font-semibold text-status-in-review", className)}>
					?
				</span>
			);
		case "done":
			// Muted like idle (DESIGN.md: muted for complete), told apart by its shape.
			return <Check role="img" aria-label={label} size={12} strokeWidth={2.5} className={cn("shrink-0 text-passive", className)} />;
		case "exited":
		case "terminated":
			// Drawn in currentColor, so a `text-*` class recolours the dots as it does the other glyphs.
			return <span role="img" aria-label={label} className={cn("inline-block size-2 shrink-0 rounded-full border border-current text-passive", className)} />;
		default:
			return <span role="img" aria-label={label} className={cn("inline-block size-2 shrink-0 rounded-full bg-current text-passive", className)} />;
	}
}

/** A chat's name, or a stand-in until it has one. */
export function sessionTitle(session: Pick<SessionView, "displayName" | "id">): string {
	return session.displayName.trim() || `Chat ${session.id.split("-").pop() ?? ""}`.trim();
}

/**
 * A chat's status as the app words it: the daemon's label, except that an
 * ended chat reads Done (the API keeps the Go daemon's "Terminated").
 */
export function statusText(session: Pick<SessionView, "status" | "displayStatus">): string {
	return session.status === "terminated" ? "Done" : session.displayStatus;
}
