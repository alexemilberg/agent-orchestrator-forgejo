import { useEffect, useRef, useState, type CSSProperties, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { Copy, Minus, PanelTop, PanelTopClose, Square, X } from "lucide-react";
import { getBridge } from "../bridge";
import {
	MAC_TRAFFIC_CLEARANCE,
	RESIZE_EDGES,
	chromePlatform,
	paintsOuterBorder,
	resizeBounds,
	showsCaptionButtons,
	showsResizeEdges,
	WINDOW_MIN,
	type DesktopWindowState,
	type ResizeEdge,
} from "../../shared/window-chrome";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "./ui/tooltip";
import { useEdgePeek } from "./EdgePeek";

/**
 * The window's own frame: a hairline border and a 36px header the app paints,
 * with minimize, maximize and close. macOS keeps the system traffic lights in
 * that header and the system window edge. The border hides while maximized or
 * fullscreen so the app sits flush against the screen.
 */
export function WindowFrame({ children }: { children: ReactNode }) {
	const bridge = getBridge();
	const platform = chromePlatform(bridge.platform);
	const [state, setState] = useState<DesktopWindowState>({ maximized: false, fullScreen: false });
	const zoomGuard = useRef(0);

	useEffect(() => {
		let active = true;
		void bridge.getWindowState().then(
			(next) => {
				if (active) setState(next);
			},
			() => {},
		);
		const unsubscribe = bridge.onWindowState((next) => setState(next));
		return () => {
			active = false;
			unsubscribe();
		};
	}, [bridge]);

	const zoom = () => {
		const now = Date.now();
		if (now - zoomGuard.current < 350) return;
		zoomGuard.current = now;
		void bridge.windowControl("toggle-maximize");
	};

	const onHeaderPointerDown = (event: ReactPointerEvent<HTMLElement>) => {
		if (event.button !== 0) return;
		if ((event.target as HTMLElement).closest("button")) return;
		if (event.detail === 2) zoom();
	};

	const onHeaderDoubleClick = (event: ReactMouseEvent<HTMLElement>) => {
		if ((event.target as HTMLElement).closest("button")) return;
		zoom();
	};

	const bordered = paintsOuterBorder(platform, state);
	const caption = showsCaptionButtons(platform);
	// Where the app paints its own caption buttons, the title bar can be kept
	// open or left to slide down, pushing the page, when the pointer reaches
	// the top edge. macOS always keeps it: the system draws the traffic lights there.
	const [keepTitlebar, toggleKeepTitlebar] = useKeepTitlebar();
	const auto = caption && !keepTitlebar;
	const peek = useEdgePeek("top", auto);
	const hidden = auto && !peek.shown;

	return (
		<div
			ref={peek.anchorRef}
			className="window-frame"
			data-platform={platform}
			data-border={bordered ? "" : undefined}
			data-titlebar={auto ? "auto" : undefined}
			style={{ "--window-traffic-clearance": `${MAC_TRAFFIC_CLEARANCE}px` } as CSSProperties}
		>
			<header
				ref={peek.panelRef}
				className="window-frame__header"
				data-shown={auto && peek.shown ? "" : undefined}
				inert={hidden ? true : undefined}
				onPointerDown={onHeaderPointerDown}
				onDoubleClick={onHeaderDoubleClick}
			>
				<span className="window-frame__title">orc</span>
				<div className="window-frame__drag" />
				{caption ? (
					<TooltipProvider>
						<div className="window-frame__controls" role="group" aria-label="Window">
							<CaptionButton label={keepTitlebar ? "Hide title bar" : "Keep title bar open"} onClick={toggleKeepTitlebar}>
								{keepTitlebar ? <PanelTopClose aria-hidden /> : <PanelTop aria-hidden />}
							</CaptionButton>
							<CaptionButton label="Minimize" onClick={() => void bridge.windowControl("minimize")}>
								<Minus aria-hidden />
							</CaptionButton>
							<CaptionButton
								label={state.maximized ? "Restore" : "Maximize"}
								zoom
								onClick={() => void bridge.windowControl("toggle-maximize")}
							>
								{state.maximized ? <Copy aria-hidden /> : <Square aria-hidden />}
							</CaptionButton>
							<CaptionButton label="Close" close onClick={() => void bridge.windowControl("close")}>
								<X aria-hidden />
							</CaptionButton>
						</div>
					</TooltipProvider>
				) : null}
			</header>
			<div className="window-frame__body">{children}</div>
			{showsResizeEdges(platform, state) ? <ResizeEdges /> : null}
		</div>
	);
}

const KEEP_TITLEBAR_KEY = "orc.titlebar-open";

/** Whether the title bar is kept open, kept across restarts. Off by default: it slides down from the top edge. */
function useKeepTitlebar(): [boolean, () => void] {
	const [keep, setKeep] = useState(() => {
		try {
			return localStorage.getItem(KEEP_TITLEBAR_KEY) === "true";
		} catch {
			return false;
		}
	});
	const toggle = () =>
		setKeep((current) => {
			const next = !current;
			try {
				localStorage.setItem(KEEP_TITLEBAR_KEY, String(next));
			} catch {
				// Storage can be unavailable; the choice then lasts until the page reloads.
			}
			return next;
		});
	return [keep, toggle];
}

function CaptionButton({
	label,
	onClick,
	close = false,
	zoom = false,
	children,
}: {
	label: string;
	onClick: () => void;
	close?: boolean;
	zoom?: boolean;
	children: ReactNode;
}) {
	return (
		<Tooltip>
			<TooltipTrigger asChild>
				<button
					type="button"
					className={["window-frame__control", close ? "window-frame__control--close" : "", zoom ? "window-frame__control--zoom" : ""].filter(Boolean).join(" ")}
					aria-label={label}
					onClick={onClick}
				>
					{children}
				</button>
			</TooltipTrigger>
			<TooltipContent side="bottom">{label}</TooltipContent>
		</Tooltip>
	);
}

function ResizeEdges() {
	const bridge = getBridge();
	const onPointerDown = (edge: ResizeEdge) => (event: ReactPointerEvent<HTMLDivElement>) => {
		if (event.button !== 0) return;
		event.preventDefault();
		event.stopPropagation();
		const handle = event.currentTarget;
		handle.setPointerCapture(event.pointerId);
		const originX = event.screenX;
		const originY = event.screenY;
		let start: { x: number; y: number; width: number; height: number } | null = null;
		let pending: { x: number; y: number; width: number; height: number } | null = null;
		let frame = 0;
		const flush = () => {
			frame = 0;
			if (pending) void bridge.setWindowBounds(pending);
		};
		void bridge.getWindowBounds().then(
			(bounds) => {
				start = bounds;
			},
			() => {},
		);
		const move = (ev: PointerEvent) => {
			if (!start) return;
			pending = resizeBounds(start, edge, ev.screenX - originX, ev.screenY - originY, WINDOW_MIN);
			if (!frame) frame = requestAnimationFrame(flush);
		};
		const up = (ev: PointerEvent) => {
			handle.removeEventListener("pointermove", move);
			handle.removeEventListener("pointerup", up);
			handle.removeEventListener("pointercancel", up);
			if (frame) cancelAnimationFrame(frame);
			if (handle.hasPointerCapture(ev.pointerId)) handle.releasePointerCapture(ev.pointerId);
		};
		handle.addEventListener("pointermove", move);
		handle.addEventListener("pointerup", up);
		handle.addEventListener("pointercancel", up);
	};

	return (
		<>
			{RESIZE_EDGES.map((edge) => (
				<div key={edge} className={`window-frame__resize window-frame__resize--${edge}`} onPointerDown={onPointerDown(edge)} />
			))}
		</>
	);
}
