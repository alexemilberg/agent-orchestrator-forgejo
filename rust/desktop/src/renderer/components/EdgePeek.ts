import { useEffect, useRef, useState, type RefObject } from "react";
import { getBridge } from "../bridge";
import { atPeekEdge, insideBox, PEEK_CLOSE_DELAY, PEEK_IGNORE, PEEK_OUTSIDE_DELAY, type PeekSide } from "../lib/edge-peek";

/** How often, in ms, to ask where the pointer is while it is over a page's drag region. */
const FOLLOW_INTERVAL = 40;
/** The same while it is out of the window and a panel is up. */
const FOLLOW_OUTSIDE_INTERVAL = 150;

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
	// `peek-shown` takes the page bar's drag region away from under it (styles.css).
	const base = `${shown ? "peek-shown " : ""}absolute inset-y-0 z-20 shadow-(--shadow-popover) transition-transform duration-panel ease-out motion-reduce:transition-none`;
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
		// Runs while the pointer is out of the window, whatever its edge says.
		let outsideTimer = 0;
		// Hidden for staying out: the edge does not peek again until the
		// pointer is back in the window. Out past the edge still counts as at
		// it, and the title bar going leaves a made-up move at the pointer's
		// last place (onPageMove), on the edge: either would bring it straight back.
		let asleep = false;
		// Where the page last saw the pointer, to tell that made-up move from a real one.
		let lastX = Number.NaN;
		let lastY = Number.NaN;
		const clearClose = () => {
			window.clearTimeout(closeTimer);
			closeTimer = 0;
		};
		const clearOutside = () => {
			window.clearTimeout(outsideTimer);
			outsideTimer = 0;
		};
		const scheduleOutsideHide = () => {
			if (!showing || outsideTimer) return;
			outsideTimer = window.setTimeout(() => {
				outsideTimer = 0;
				clearClose();
				hide();
				// A menu or dialog it opened kept it: try again once that is gone.
				if (showing) scheduleOutsideHide();
				else asleep = true;
			}, PEEK_OUTSIDE_DELAY);
		};
		const show = () => {
			clearClose();
			clearOutside();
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
			const moved = e.clientX !== lastX || e.clientY !== lastY;
			lastX = e.clientX;
			lastY = e.clientY;
			const inside = insideWindow(e.clientX, e.clientY);
			// The page sees the pointer (or a held one dragged out): it is back.
			if (e.buttons !== 0 || inside) clearOutside();
			if (asleep) {
				if (!moved || !inside) return;
				asleep = false;
			}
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
			if (box && e.buttons === 0 && !asleep && atPeekEdge(side, box, e.clientX, e.clientY)) show();
			else if (showing && overPanel(e)) clearClose();
			else if (showing) scheduleHide();
			// Unfocused, the window's cursor is not followed (see followCursor),
			// so nothing would notice the pointer staying out: assume it has
			// left, and let a move back over the page say otherwise. Not onto a
			// drag region (the title bar): the pointer is still in the window there.
			if (!document.hasFocus() && e.buttons === 0 && !leftOntoDragRegion(e)) scheduleOutsideHide();
		};
		// Over a drag region the page gets no pointer moves, so the window's
		// cursor stands in for them (see followCursor). While the window is
		// being dragged, a button is down: do not peek then. Says whether the
		// panel is still up, so the cursor stays followed until it is gone.
		const onCursor = (x: number, y: number, dragging: boolean): boolean => {
			const inside = insideWindow(x, y);
			// Back in the window wakes it; out past the edge does not.
			if (asleep) {
				if (!inside) return showing;
				asleep = false;
			}
			const box = anchorRef.current?.getBoundingClientRect();
			if (!box) return showing;
			const edge = atPeekEdge(side, box, x, y);
			if (!showing) {
				if (edge && !dragging) show();
				return showing;
			}
			const panel = panelRef.current?.getBoundingClientRect();
			if (edge || (panel !== undefined && insideBox(panel, x, y))) clearClose();
			else scheduleHide();
			// Past the edge keeps the panel, but only for a while, and not while
			// a button is held (a resize dragged out). The timer outlives the
			// poll, so it still fires if the window loses focus.
			if (inside || dragging) clearOutside();
			else scheduleOutsideHide();
			return showing;
		};

		window.addEventListener("pointermove", onMove);
		document.documentElement.addEventListener("mouseleave", onLeave);
		const unfollow = followCursor(onCursor);
		return () => {
			clearClose();
			clearOutside();
			unfollow();
			window.removeEventListener("pointermove", onMove);
			document.documentElement.removeEventListener("mouseleave", onLeave);
		};
	}, [side, enabled]);

	return { anchorRef, panelRef, shown, mounted };
}

/** Takes the pointer's place; says whether its panel is up. */
type CursorListener = (x: number, y: number, dragging: boolean) => boolean;

const cursorListeners = new Set<CursorListener>();
/** Bumped on each start and stop, so a poll from an earlier run drops its answer. */
let followRun = 0;
let following = false;
let followTimer = 0;

/**
 * Tells `listener` where the pointer is while the page cannot see it: from
 * the moment it leaves the page until it is back over the page, or out of the
 * window with no panel up, or the window loses focus (another app may be over
 * it then), or the window cannot say. Not by drag region: the window's 1px
 * border between them is neither, and a quick move across it must not end the
 * run. One poll serves every listener. `dragging` is set while the user moves
 * the window, or for a run that began with a button held (a selection dragged
 * out): the window cannot report its buttons. Returns an unsubscribe.
 */
function followCursor(listener: CursorListener): () => void {
	if (cursorListeners.size === 0) {
		window.addEventListener("pointermove", onPageMove);
		window.addEventListener("blur", stopFollowing);
		document.documentElement.addEventListener("mouseleave", startFollowing);
	}
	cursorListeners.add(listener);
	return () => {
		cursorListeners.delete(listener);
		if (cursorListeners.size > 0) return;
		stopFollowing();
		window.removeEventListener("pointermove", onPageMove);
		window.removeEventListener("blur", stopFollowing);
		document.documentElement.removeEventListener("mouseleave", startFollowing);
	};
}

/**
 * The pointer is back over the page. A move that lands on a drag region is
 * not that: Chromium makes one up when the page slides under a still pointer
 * (the title bar pushing it down), at the pointer's last known place, which
 * the window may since have taken.
 */
function onPageMove(e: PointerEvent) {
	if (!following) return;
	if (e.target instanceof Element && inDragRegion(e.target)) return;
	stopFollowing();
}

/**
 * Whether the window drags by `el`: the nearest element that sets an app
 * region decides. Read from the computed style, so a bar that has given up
 * its region (a peeking sidebar or a dialog over it, styles.css) is not one.
 */
function inDragRegion(el: Element): boolean {
	for (let node: Element | null = el; node; node = node.parentElement) {
		const style = getComputedStyle(node);
		const region = style.getPropertyValue("app-region") || style.getPropertyValue("-webkit-app-region");
		if (region === "drag") return true;
		if (region === "no-drag") return false;
	}
	return false;
}

/** Whether a leave from the page went onto one of the window's drag regions, not out of it. */
function leftOntoDragRegion(e: MouseEvent): boolean {
	const at = document.elementFromPoint(e.clientX, e.clientY);
	return at !== null && inDragRegion(at);
}

function stopFollowing() {
	if (!following) return;
	following = false;
	followRun++;
	window.clearTimeout(followTimer);
}

function startFollowing(e: MouseEvent) {
	// Unfocused, another app may be over the window, where the pointer is not ours.
	if (following || !document.hasFocus()) return;
	following = true;
	const run = ++followRun;
	const bridge = getBridge();
	const held = e.buttons !== 0;
	const poll = () => {
		bridge
			.getCursorPoint()
			.then((point) => {
				if (run !== followRun) return;
				if (!point) return stopFollowing();
				let panelUp = false;
				for (const listener of cursorListeners) {
					if (listener(point.x, point.y, held || point.moving)) panelUp = true;
				}
				if (run !== followRun) return;
				// Out of the window with a panel up (left through its edge), it
				// only has to notice the pointer coming back or going elsewhere.
				if (insideWindow(point.x, point.y)) followTimer = window.setTimeout(poll, FOLLOW_INTERVAL);
				else if (panelUp) followTimer = window.setTimeout(poll, FOLLOW_OUTSIDE_INTERVAL);
				else stopFollowing();
			})
			// A failed poll ends the run, so the next leave starts a new one.
			.catch(() => {
				if (run === followRun) stopFollowing();
			});
	};
	poll();
}

function insideWindow(x: number, y: number): boolean {
	return x >= 0 && y >= 0 && x < window.innerWidth && y < window.innerHeight;
}

/** A menu, popover or dialog is up (tooltips aside): the sidebar may have opened it, so it stays. */
function overlayOpen(): boolean {
	return document.querySelector('[data-radix-popper-content-wrapper]:not(:has([role="tooltip"])), [role="dialog"], [role="alertdialog"]') !== null;
}
