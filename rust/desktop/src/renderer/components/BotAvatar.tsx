import type { ReactNode } from "react";
import { cn } from "@/lib/utils";
import type { BotLook, BotShape, BotStatus } from "../lib/bots";

// Drawn in a 48px box. Pointed shapes are rounded by a stroke in the fill's colour.
const SHAPES: Record<BotShape, { body: ReactNode; eyes: [x: number, y: number] }> = {
	circle: { body: <circle cx={24} cy={24} r={21} />, eyes: [28, 18] },
	pebble: { body: <ellipse cx={24} cy={24} rx={22} ry={18.5} transform="rotate(-14 24 24)" />, eyes: [28, 19] },
	square: { body: <rect x={5} y={5} width={38} height={38} rx={11} />, eyes: [28, 18] },
	pill: { body: <rect x={2} y={10} width={44} height={28} rx={14} />, eyes: [30, 21] },
	triangle: { body: <path d="M24 10 40 37H8Z" strokeWidth={11} />, eyes: [24, 27] },
	hexagon: { body: <path d="M24 6 39 15v18L24 42 9 33V15Z" strokeWidth={7} />, eyes: [28, 19] },
	cloud: {
		body: (
			<>
				<circle cx={21} cy={17} r={11} />
				<circle cx={34} cy={20} r={9.5} />
				<circle cx={12} cy={28} r={10} />
				<circle cx={37} cy={30} r={9} />
				<circle cx={25} cy={31} r={11} />
			</>
		),
		eyes: [28, 22],
	},
	drop: { body: <path d="M24 5C28 13 39 19 39 30A15 15 0 0 1 9 30C9 19 20 13 24 5Z" strokeWidth={3} />, eyes: [26, 27] },
};

/**
 * A bot's face: its shape and colour with two eyes, so it is known at a
 * glance. The eyes look about while it works; a dot says it waits for an
 * answer. `lively` lets an idle one blink (the large one on the new-bot page).
 * Decorative: the bot's name is always beside it, and its status is spelled
 * out where it matters.
 */
export function BotAvatar({ look, size, status = "idle", lively = false, className }: { look: BotLook; size: number; status?: BotStatus; lively?: boolean; className?: string }) {
	const { body, eyes } = SHAPES[look.shape];
	const color = `var(--account-color-${look.color})`;
	return (
		<span aria-hidden className={cn("relative inline-flex shrink-0", className)} style={{ width: size, height: size }}>
			<svg viewBox="0 0 48 48" width={size} height={size}>
				<g fill={color} stroke={color} strokeWidth={0} strokeLinejoin="round">
					{body}
				</g>
				<g className={status === "working" ? "bot-eyes-working" : lively ? "bot-eyes-lively" : undefined} fill="white">
					{[-4.5, 4.5].map((dx) => (
						<rect key={dx} x={eyes[0] + dx - 1.8} y={eyes[1] - 4} width={3.6} height={8} rx={1.8} transform={`rotate(-12 ${eyes[0] + dx} ${eyes[1]})`} />
					))}
				</g>
			</svg>
			{status === "waiting" && size >= 24 ? <span className="absolute right-0 bottom-0 size-2.5 rounded-full border-2 border-sidebar bg-status-in-review" /> : null}
		</span>
	);
}
