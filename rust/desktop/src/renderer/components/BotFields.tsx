import type { KeyboardEvent } from "react";
import { Pressable } from "@/components/ui/pressable";
import { cn } from "@/lib/utils";
import { BOT_COLORS, BOT_SHAPES, type BotLook } from "../lib/bots";
import { BotAvatar } from "./BotAvatar";

export const botTextareaClass =
	"resize-none rounded-(--radius-control) bg-input/50 px-3 py-2 text-body text-foreground outline-none placeholder:text-muted-foreground focus-visible:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring";

/** Arrow keys move between a radio group's choices and pick them. */
function onRadioKeys(e: KeyboardEvent<HTMLDivElement>) {
	const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
	if (!step) return;
	const radios = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
	const next = radios[(radios.indexOf(document.activeElement as HTMLButtonElement) + step + radios.length) % radios.length];
	e.preventDefault();
	next?.focus();
	next?.click();
}

/** A bot's colour and shape. */
export function LookPicker({ look, onChange }: { look: BotLook; onChange: (look: BotLook) => void }) {
	const choice = (checked: boolean) =>
		cn("grid shrink-0 place-items-center rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring", checked ? "bg-interactive-active" : "hover:bg-interactive-hover");
	return (
		<div className="flex flex-col items-center gap-2">
			<div role="radiogroup" aria-label="Colour" onKeyDown={onRadioKeys} className="flex">
				{BOT_COLORS.map((color) => (
					<Pressable key={color} role="radio" aria-checked={look.color === color} aria-label={color} title={color} tabIndex={look.color === color ? 0 : -1} onClick={() => onChange({ ...look, color })} className={cn("size-8", choice(look.color === color))}>
						<span className={cn("size-4 rounded-full", look.color === color && "ring-2 ring-foreground ring-offset-2 ring-offset-background")} style={{ backgroundColor: `var(--account-color-${color})` }} />
					</Pressable>
				))}
			</div>
			<div role="radiogroup" aria-label="Shape" onKeyDown={onRadioKeys} className="flex">
				{BOT_SHAPES.map((shape) => (
					<Pressable key={shape} role="radio" aria-checked={look.shape === shape} aria-label={shape} title={shape} tabIndex={look.shape === shape ? 0 : -1} onClick={() => onChange({ ...look, shape })} className={cn("size-10", choice(look.shape === shape))}>
						<BotAvatar look={{ ...look, shape }} size={26} />
					</Pressable>
				))}
			</div>
		</div>
	);
}
