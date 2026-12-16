/**
 * A hidden panel slides in as soon as the pointer reaches the window edge it
 * lives on, and slides away once the pointer leaves it. A sidebar slides in
 * over the page; the window's title bar pushes the page down.
 *
 * The side bands reach over controls near the edge: the page header's show
 * buttons and the chat's scrollbar thumb. Reaching the band on one of those
 * does not peek (see PEEK_IGNORE), so they stay usable. The top band is
 * thinner instead: the page header's tabs and buttons run along the whole top
 * edge, and the title bar must still open from above them.
 */

export type PeekSide = "left" | "right" | "top";

/** How close to a side edge, in px, the pointer must be. */
export const PEEK_EDGE = 10;
/** How close to the top edge, in px, the pointer must be. */
export const PEEK_TOP_EDGE = 4;
/** How long the pointer may stray from the panel before it hides. */
export const PEEK_CLOSE_DELAY = 120;
/**
 * How long the pointer may stay out of the window past the panel's edge
 * before it hides. Past the edge keeps a panel up (a quick swipe overshoots),
 * but not for good.
 */
export const PEEK_OUTSIDE_DELAY = 3000;
/** Controls in a side band that the pointer means to use, not to peek past. */
export const PEEK_IGNORE = 'button, a, input, textarea, select, [role="button"], [role="tab"], [data-slot="scroll-area-thumb"]';

export interface PeekBox {
	left: number;
	right: number;
	top: number;
	bottom: number;
}

/** Whether a pointer at (x, y) is against `side` of the box, alongside it. Past the edge counts too. */
export function atPeekEdge(side: PeekSide, box: PeekBox, x: number, y: number, edge = side === "top" ? PEEK_TOP_EDGE : PEEK_EDGE): boolean {
	if (side === "top") return x >= box.left && x <= box.right && y <= box.top + edge;
	if (y < box.top || y > box.bottom) return false;
	return side === "left" ? x <= box.left + edge : x >= box.right - edge;
}

/** Whether (x, y) falls inside the box. */
export function insideBox(box: PeekBox, x: number, y: number): boolean {
	return x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
}
