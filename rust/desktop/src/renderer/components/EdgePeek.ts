import { useEffect, useRef, useState, type RefObject } from "react";
import { atPeekEdge, insideBox, PEEK_CLOSE_DELAY, PEEK_IGNORE, type PeekSide } from "../lib/edge-peek";

export interface EdgePeek {
	/** The area whose edge the pointer rests on; the sidebar overlays it. */
	anchorRef: RefObject<HTMLDivElement | null>;
	/** The sidebar while it overlays the page. */
	panelRef: RefObject<HTMLElement | null>;
	/** The sidebar is showing over the page. */
	shown: boolean;
	/** The sidebar has peeked since it was hidden, so it stays mounted to slide out and back. */
	mounted: boolean;
}

/** What a sidebar needs to draw itself as a peek overlay. */
export interface PeekOverlay {
	shown: boolean;
	ref: RefObject<HTMLElement | null>;
}

/**
 * The overlay's own classes: pinned to its side of the anchor (which must be
 * positioned), above the page with a transient-layer shadow, sliding on
 * transform only. Hidden, it sits a little past the edge so its shadow does
 * not show; mounting while shown slides in from there too.
 */
export function peekOverlayClass(side: PeekSide, shown: boolean): string {
	const base = "absolute inset-y-0 z-20 shadow-(--shadow-popover) transition-transform duration-panel ease-out motion-reduce:transition-none";
	if (side === "left") {
		return `${base} left-0 ${shown ? "translate-x-0 starting:translate-x-[calc(-100%-16px)]" : "translate-x-[calc(-100%-16px)]"}`;
	}
	return `${base} right-0 ${shown ? "translate-x-0 starting:translate-x-[calc(100%+16px)]" : "translate-x-[calc(100%+16px)]"}`;
}

/**
 * Shows a hidden panel (a sidebar, or the title bar) over the page as soon as
 * the pointer reaches its edge (see lib/edge-peek). It stays while the pointer
 * is over it, a button is held (a resize drag), or a menu or dialog it opened
 * is up, and slides away shortly after the pointer leaves. `enabled` is false
 * while the panel is open in the layout, or absent.
 */
export function useEdgePeek(side: PeekSide, enabled: boolean): EdgePeek {
	const anchorRef = useRef<HTMLDivElement | null>(null);
	const panelRef = useRef<HTMLElement | null>(null);
	const [shown, setShown] = useState(false);
	const [mounted, setMounted] = useState(false);

	useEffect(() => {
		if (!enabled) {
			setShown(false);
			setMounted(false);
			return;
		}
		let showing = false;
		let closeTimer = 0;
		const clearClose = () => {
			window.clearTimeout(closeTimer);
			closeTimer = 0;
		};
		const show = () => {
			clearClose();
			if (showing || overlayOpen()) return;
			showing = true;
			setMounted(true);
			setShown(true);
		};
		const hide = () => {
			closeTimer = 0;
			if (overlayOpen()) return;
			showing = false;
			setShown(false);
		};
		const scheduleHide = () => {
			if (!closeTimer) closeTimer = window.setTimeout(hide, PEEK_CLOSE_DELAY);
		};

		const onMove = (e: PointerEvent) => {
			if (e.pointerType === "touch") return;
			const box = anchorRef.current?.getBoundingClientRect();
			if (!box) return;
			const edge = atPeekEdge(side, box, e.clientX, e.clientY);
			if (!showing) {
				// Controls in a side band stay usable; the top band is thin enough not to need it.
				const onControl = side !== "top" && e.target instanceof Element && e.target.closest(PEEK_IGNORE) !== null;
				if (edge && e.buttons === 0 && !onControl) show();
				return;
			}
			const target = e.target instanceof Node ? e.target : null;
			const over = edge || (target !== null && panelRef.current?.contains(target) === true) || overPanel(e);
			if (over || e.buttons !== 0) clearClose();
			else scheduleHide();
		};
		// The title bar's drag region takes the pointer away from the page
		// (the window reports a leave), so position decides, not the target.
		const overPanel = (e: MouseEvent) => {
			const panel = panelRef.current?.getBoundingClientRect();
			return panel !== undefined && insideBox(panel, e.clientX, e.clientY);
		};
		// A quick swipe can leave the window between two moves without one
		// landing in the band: leaving through this side peeks too. Leaving
		// onto the shown panel (its drag region) keeps it; anywhere else hides it.
		const onLeave = (e: MouseEvent) => {
			const box = anchorRef.current?.getBoundingClientRect();
			if (box && e.buttons === 0 && atPeekEdge(side, box, e.clientX, e.clientY)) show();
			else if (showing && overPanel(e)) clearClose();
			else if (showing) scheduleHide();
		};

		window.addEventListener("pointermove", onMove);
		document.documentElement.addEventListener("mouseleave", onLeave);
		return () => {
			clearClose();
			window.removeEventListener("pointermove", onMove);
			document.documentElement.removeEventListener("mouseleave", onLeave);
		};
	}, [side, enabled]);

	return { anchorRef, panelRef, shown, mounted };
}

/** A menu, popover or dialog is up (tooltips aside): the sidebar may have opened it, so it stays. */
function overlayOpen(): boolean {
	return document.querySelector('[data-radix-popper-content-wrapper]:not(:has([role="tooltip"])), [role="dialog"], [role="alertdialog"]') !== null;
}
