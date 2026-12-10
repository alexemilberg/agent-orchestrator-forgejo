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
			// A plain mouse wheel scrolls the strip sideways, since it has no scrollbar.
			// Marks the strip while tabs are scrolled under a pinned one, for its edge shadow.
			onScroll={(e) => {
				e.currentTarget.dataset.scrolled = String(e.currentTarget.scrollLeft > 0);
			}}
			onWheel={(e) => {
				if (e.deltaX === 0 && e.deltaY !== 0) e.currentTarget.scrollLeft += e.deltaY;
			}}
			// Once the strip overflows, a middle-click starts Chromium's autoscroll
			// cursor on mousedown and never delivers the auxclick that closes a tab.
			// Capture so a child that stops the bubble cannot leave the gesture live.
			onMouseDownCapture={(e) => {
				if (e.button === 1) e.preventDefault();
			}}
			className={cn("relative flex h-full min-w-0 items-stretch overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden", className)}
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
	/** Stays at the strip's left edge while the other tabs scroll under it. */
	pinned?: boolean;
	title?: string;
	className?: string;
	children: React.ReactNode;
}

export function Tab({ active, onSelect, onClose, closeLabel = "Close tab", pinned = false, title, className, children }: TabProps) {
	const root = React.useRef<HTMLDivElement>(null);
	// A newly selected tab scrolls into view when the strip overflows, clear of the pinned tab.
	React.useEffect(() => {
		const tab = root.current;
		const strip = tab?.parentElement;
		if (!active || pinned || !tab || !strip) return;
		const cover = strip.querySelector<HTMLElement>('[data-pinned="true"]')?.offsetWidth ?? 0;
		const left = tab.offsetLeft; // The strip is the tabs' offset parent.
		if (left - cover < strip.scrollLeft) strip.scrollLeft = left - cover;
		else if (left + tab.offsetWidth > strip.scrollLeft + strip.clientWidth) strip.scrollLeft = left + tab.offsetWidth - strip.clientWidth;
	}, [active, pinned]);
	return (
		<div
			ref={root}
			data-active={active}
			data-pinned={pinned}
			title={title}
			className={cn(
				// Editor tabs: as tall as the bar, square, flat; a hairline between them.
				"group/tab relative isolate flex h-full min-w-0 shrink-0 items-center border-r border-border text-label text-muted-foreground hover:text-foreground data-[active=true]:text-foreground",
				// The fill sits on its own layer, so a pinned tab stays opaque over the tabs scrolling under it.
				"before:pointer-events-none before:absolute before:inset-0 before:-z-10 hover:before:bg-interactive-hover data-[active=true]:before:bg-interactive-active",
				// The selected tab's accent underline.
				"after:pointer-events-none after:absolute after:inset-x-0 after:bottom-0 after:h-0.5 data-[active=true]:after:bg-logo-accent",
				pinned && "sticky left-0 z-10 bg-background [[data-scrolled=true]>&]:border-r-border-strong",
				className,
			)}
		>
			<button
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
			{pinned ? (
				// While tabs scroll under the pinned one, fade the sliver at its edge so it does not read as part of this tab.
				<span
					aria-hidden
					className="pointer-events-none absolute inset-y-0 left-full w-3 bg-linear-to-r from-background to-transparent opacity-0 [[data-scrolled=true]>*>&]:opacity-100"
				/>
			) : null}
		</div>
	);
}
