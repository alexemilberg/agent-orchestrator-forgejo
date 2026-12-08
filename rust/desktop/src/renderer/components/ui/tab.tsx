import * as React from "react";
import { X } from "lucide-react";
import { cn } from "../../lib/utils";
import { Button } from "./button";

/**
 * A strip of tabs in a 36px top bar (DESIGN.md: tabs keep `role="tab"` and
 * `aria-selected`, with `data-active` for the look). The arrow keys, Home and
 * End move between tabs and select them; Delete closes a closable one.
 */
export function TabStrip({ label, className, children }: { label: string; className?: string; children: React.ReactNode }) {
	const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
		const tabs = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
		const at = tabs.indexOf(document.activeElement as HTMLButtonElement);
		if (at < 0) return;
		const next =
			e.key === "ArrowRight" ? (at + 1) % tabs.length
			: e.key === "ArrowLeft" ? (at - 1 + tabs.length) % tabs.length
			: e.key === "Home" ? 0
			: e.key === "End" ? tabs.length - 1
			: -1;
		if (next < 0) return;
		e.preventDefault();
		tabs[next]!.focus();
		tabs[next]!.click();
	};
	return (
		<div
			role="tablist"
			aria-label={label}
			onKeyDown={onKeyDown}
			className={cn("flex h-full min-w-0 items-stretch overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden", className)}
		>
			{children}
		</div>
	);
}

export interface TabProps {
	active: boolean;
	onSelect: () => void;
	/** Shows a ✕; middle-click and Delete close too. */
	onClose?: () => void;
	/** The ✕'s name, e.g. "Close lib.rs". */
	closeLabel?: string;
	title?: string;
	className?: string;
	children: React.ReactNode;
}

export function Tab({ active, onSelect, onClose, closeLabel = "Close tab", title, className, children }: TabProps) {
	const ref = React.useRef<HTMLButtonElement>(null);
	// A newly selected tab scrolls into view when the strip overflows.
	React.useEffect(() => {
		if (active) ref.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
	}, [active]);
	return (
		<div
			data-active={active}
			title={title}
			className={cn(
				// Editor tabs: as tall as the bar, square, flat; a hairline between them.
				"group/tab relative flex h-full min-w-0 shrink-0 items-center border-r border-border text-label text-muted-foreground",
				"hover:bg-interactive-hover hover:text-foreground data-[active=true]:bg-interactive-active data-[active=true]:text-foreground",
				className,
			)}
		>
			<button
				ref={ref}
				type="button"
				role="tab"
				aria-selected={active}
				tabIndex={active ? 0 : -1}
				onClick={onSelect}
				onAuxClick={(e) => {
					if (e.button === 1 && onClose) {
						e.preventDefault();
						onClose();
					}
				}}
				onKeyDown={(e) => {
					if (e.key === "Delete" && onClose) {
						e.preventDefault();
						onClose();
					}
				}}
				className={cn(
					"flex h-full min-w-0 flex-1 items-center gap-2 pl-3 outline-none select-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
					onClose ? "pr-1" : "pr-3",
				)}
			>
				{children}
			</button>
			{onClose ? (
				<Button variant="quiet" size="icon-xs" tabIndex={-1} aria-label={closeLabel} title={closeLabel} onClick={onClose} className="mr-1.5 size-5 opacity-0 group-hover/tab:opacity-100 group-data-[active=true]/tab:opacity-100 focus-visible:opacity-100 [&_svg]:size-3">
					<X />
				</Button>
			) : null}
		</div>
	);
}
