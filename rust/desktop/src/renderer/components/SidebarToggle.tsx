import { createContext, useCallback, useContext, useEffect, useState } from "react";
import { PanelLeft, PanelLeftClose } from "lucide-react";
import { Button } from "@/components/ui/button";

/**
 * Whether the project sidebar is showing. The sidebar carries its own hide
 * button; while it is hidden, each page header shows one to bring it back.
 * Ctrl+B (Cmd+B on macOS) toggles it, as in the main app.
 */

interface SidebarState {
	open: boolean;
	toggle: () => void;
	/** True in a window with no sidebar at all (a chat in its own window): no toggle shows. */
	absent?: boolean;
}

const SidebarContext = createContext<SidebarState>({ open: true, toggle: () => {} });

const STORAGE_KEY = "aors.sidebar-open";
const isMac = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform);
export const SIDEBAR_SHORTCUT = isMac ? "⌘B" : "Ctrl+B";

/** The sidebar's open state, kept across restarts, with the keyboard shortcut wired up. */
export function useSidebarState(): SidebarState {
	const [open, setOpen] = useState(() => {
		try {
			return localStorage.getItem(STORAGE_KEY) !== "false";
		} catch {
			return true;
		}
	});
	const toggle = useCallback(() => {
		setOpen((current) => {
			const next = !current;
			try {
				localStorage.setItem(STORAGE_KEY, String(next));
			} catch {
				// Storage can be unavailable; the choice then lasts until the page reloads.
			}
			return next;
		});
	}, []);
	useEffect(() => {
		const onKeyDown = (e: KeyboardEvent) => {
			if (e.key.toLowerCase() !== "b" || e.shiftKey || e.altKey || e.isComposing) return;
			if (!(isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey)) return;
			e.preventDefault();
			toggle();
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, [toggle]);
	return { open, toggle };
}

export const SidebarProvider = SidebarContext.Provider;

/** For a window without a sidebar. */
export const NO_SIDEBAR: SidebarState = { open: false, toggle: () => {}, absent: true };

/** Whether page headers lead with the show-sidebar button: the sidebar exists but is hidden. */
export function useHeaderSidebarToggle(): boolean {
	const { open, absent } = useContext(SidebarContext);
	return !open && !absent;
}

export function useSidebar(): SidebarState {
	return useContext(SidebarContext);
}

/**
 * The show/hide button. `when="closed"` renders it only while the sidebar is
 * hidden (page headers); `when="open"` only while it shows (the sidebar itself).
 */
export function SidebarToggle({ when }: { when: "open" | "closed" }) {
	const { open, toggle, absent } = useSidebar();
	if (absent || open !== (when === "open")) return null;
	const label = open ? "Hide sidebar" : "Show sidebar";
	return (
		<Button variant="quiet" size="icon-sm" aria-label={label} aria-expanded={open} title={`${label} (${SIDEBAR_SHORTCUT})`} onClick={toggle}>
			{open ? <PanelLeftClose /> : <PanelLeft />}
		</Button>
	);
}
