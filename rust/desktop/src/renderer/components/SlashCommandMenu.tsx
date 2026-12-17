// The composer's `/` menu: the agent's slash commands (skills included),
// filtered as the user types the first word of a message.
//
// Not an OptionMenu: a Radix menu takes focus, and the textarea must keep it
// so every keystroke still reaches the message and re-filters the list. So
// it is a plain panel over the composer, wired to the textarea's own keys
// (the listbox pattern, `aria-activedescendant` on the textarea), drawn with
// the option menu's panel and rows.

import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { CornerDownLeft } from "lucide-react";

import type { ConversationSkill } from "../../shared/bridge";
import { useSlashCommands, type SlashCommandSource } from "../hooks";
import { applyCommand, canonicalCommand, enterPicks, matchCommands, slashQuery } from "../lib/slash-commands";
import { cn } from "../lib/utils";
import { OPTION_MENU_ROW } from "./ui/option-menu";

export interface SlashMenu {
	/** The panel, or null while it is closed. Render it inside the composer's `relative` box. */
	menu: React.ReactNode;
	/** Call first from the textarea's `onKeyDown`; true when the menu took the key. */
	onKeyDown: (e: KeyboardEvent<HTMLTextAreaElement>) => boolean;
	/** Spread onto the textarea. */
	textareaProps: {
		onSelect: () => void;
		onFocus: () => void;
		onBlur: () => void;
		"aria-autocomplete": "list";
		"aria-controls"?: string;
		"aria-activedescendant"?: string;
	};
	/** Call from the textarea's `onChange`, so the menu follows the caret. */
	noteCaret: () => void;
	/**
	 * The message to send: a command typed in another case, spelled as the
	 * agent lists it. Uses the list loaded when the box took focus; not one
	 * from another project, whose commands may be spelled otherwise here.
	 */
	normalize: (message: string) => string;
}

/**
 * The `/` menu for a composer whose message is `text`. A pick writes
 * `/name ` over the first word; the message then goes to the agent as typed.
 */
export function useSlashMenu({
	text,
	setText,
	area,
	source,
	enabled,
	placement = "above",
}: {
	text: string;
	setText: (text: string) => void;
	area: RefObject<HTMLTextAreaElement | null>;
	source: SlashCommandSource;
	enabled: boolean;
	/** Where the panel opens: over the composer, or under one near the top of a page. */
	placement?: "above" | "below";
}): SlashMenu {
	const id = useId();
	const [caret, setCaret] = useState(0);
	// Shown only while the message box has focus: elsewhere its keys cannot reach it.
	const [focused, setFocused] = useState(false);
	// The highlighted command by name, so a list that reloads under it keeps it.
	const [highlightedName, setHighlightedName] = useState<string | null>(null);
	// Escape closes the menu for this exact message; typing reopens it.
	const [dismissed, setDismissed] = useState<string | null>(null);
	// Bumped each time the menu opens, to load the list again.
	const [opens, setOpens] = useState(0);
	const pendingCaret = useRef<number | null>(null);

	// Any edit ends a dismissal, so retyping the same text reopens the menu;
	// so does another chat or agent.
	useEffect(() => {
		if (dismissed !== null && text !== dismissed) setDismissed(null);
	}, [text, dismissed]);
	const sourceKey = JSON.stringify(source);
	useEffect(() => setDismissed(null), [sourceKey]);
	// A box disabled while focused may never report the blur, and one that
	// kept focus through it reports no new focus: read it from the page.
	useEffect(() => {
		setFocused(enabled && document.activeElement === area.current);
	}, [enabled, area]);
	const query = enabled && focused && dismissed !== text ? slashQuery(text, caret) : null;
	const isOpen = query !== null;
	// Loaded when the box takes focus (so a command sent straight away can
	// still be spelled right) and again each time the menu opens.
	useEffect(() => {
		if (focused) setOpens((n) => n + 1);
	}, [focused]);
	useEffect(() => {
		if (isOpen) setOpens((n) => n + 1);
	}, [isOpen]);
	const { skills: commands, fromOtherProject } = useSlashCommands(source, opens, enabled);
	const items = query === null ? [] : matchCommands(commands, query);
	// Typing starts again from the best match.
	useEffect(() => setHighlightedName(null), [query]);
	const highlighted = Math.max(
		0,
		items.findIndex((c) => c.name === highlightedName),
	);
	const highlight = (index: number) => setHighlightedName(items[index]?.name ?? null);

	// A pick moves the caret to after the inserted name, once the text is in.
	useLayoutEffect(() => {
		const el = area.current;
		if (el && pendingCaret.current !== null) {
			el.setSelectionRange(pendingCaret.current, pendingCaret.current);
			setCaret(pendingCaret.current);
			pendingCaret.current = null;
		}
	}, [text, area]);

	const noteCaret = () => setCaret(area.current?.selectionStart ?? 0);

	const pick = (command: ConversationSkill) => {
		const next = applyCommand(text, command.name);
		const el = area.current;
		el?.focus();
		if (next.text === text) {
			// Already written out: nothing re-renders, so move the caret past it now.
			el?.setSelectionRange(next.caret, next.caret);
			setCaret(next.caret);
			return;
		}
		pendingCaret.current = next.caret;
		setText(next.text);
	};

	const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
		if (items.length === 0 || e.nativeEvent.isComposing) return false;
		const move = (by: number) => highlight((highlighted + by + items.length) % items.length);
		switch (e.key) {
			case "ArrowDown":
				move(1);
				break;
			case "ArrowUp":
				move(-1);
				break;
			case "Enter":
			case "Tab": {
				if (e.shiftKey) return false;
				const target = items[highlighted];
				// Enter sends what was typed unless it is the start of the highlighted name.
				if (e.key === "Enter" && !enterPicks(query ?? "", target.name)) return false;
				// Tab completes (fixing the case); on a name already written out
				// exactly it moves focus on as usual.
				if (e.key === "Tab" && query === target.name) return false;
				pick(target);
				break;
			}
			case "Escape":
				setDismissed(text);
				break;
			default:
				return false;
		}
		e.preventDefault();
		return true;
	};

	const listId = `${id}-slash`;
	const optionId = (i: number) => `${listId}-${i}`;
	const open = items.length > 0;
	return {
		menu: open ? (
			<SlashCommandList
				id={listId}
				optionId={optionId}
				items={items}
				highlighted={highlighted}
				placement={placement}
				fromOtherProject={fromOtherProject === true}
				onPick={pick}
				onHover={highlight}
			/>
		) : null,
		onKeyDown,
		noteCaret,
		normalize: (message) => (fromOtherProject ? message : canonicalCommand(message, commands)),
		textareaProps: {
			onSelect: noteCaret,
			onFocus: () => setFocused(true),
			onBlur: () => setFocused(false),
			"aria-autocomplete": "list",
			"aria-controls": open ? listId : undefined,
			"aria-activedescendant": open ? optionId(highlighted) : undefined,
		},
	};
}

function SlashCommandList({
	id,
	optionId,
	items,
	highlighted,
	placement,
	fromOtherProject,
	onPick,
	onHover,
}: {
	id: string;
	optionId: (index: number) => string;
	items: ConversationSkill[];
	highlighted: number;
	placement: "above" | "below";
	fromOtherProject: boolean;
	onPick: (command: ConversationSkill) => void;
	onHover: (index: number) => void;
}) {
	const list = useRef<HTMLUListElement>(null);
	// Keep a row moved to by keyboard in view.
	useEffect(() => {
		list.current?.querySelector<HTMLElement>(`[data-index="${highlighted}"]`)?.scrollIntoView({ block: "nearest" });
	}, [highlighted]);

	return (
		<div
			// Against the composer, as wide as it up to a readable line.
			className={cn(
				"absolute left-0 z-overlay settings-menu-surface w-full max-w-[min(480px,100%)]",
				placement === "above" ? "bottom-full mb-1.5" : "top-full mt-1.5",
			)}
			// The textarea keeps focus: a press here must not take it on its way to the click.
			onMouseDown={(e) => e.preventDefault()}
		>
			{fromOtherProject ? (
				// No chat here has run yet: the list is another project's, and its project skills may not exist here.
				<p id={`${id}-note`} className="m-0 px-2 py-1.5 text-micro tracking-wide text-passive">
					From a chat in another project; some may not apply here
				</p>
			) : null}
			<ul
				ref={list}
				id={id}
				role="listbox"
				aria-label="Slash commands"
				aria-describedby={fromOtherProject ? `${id}-note` : undefined}
				className="m-0 flex list-none flex-col p-0"
			>
				{items.map((command, i) => {
					const active = i === highlighted;
					return (
						<li
							key={command.name}
							id={optionId(i)}
							role="option"
							aria-selected={active}
							data-index={i}
							data-active={active || undefined}
							onClick={() => onPick(command)}
							onMouseMove={() => !active && onHover(i)}
							className={cn(OPTION_MENU_ROW, "cursor-pointer")}
						>
							{/* One line: the name to scan for, what it takes, then what it does, quieter. */}
							<span className="flex min-w-0 flex-1 items-baseline gap-2">
								<span className="max-w-3/5 shrink-0 truncate text-foreground">
									/{command.name}
									{command.inputHint ? <span className="text-passive"> {command.inputHint}</span> : null}
								</span>
								{command.description ? <span className="min-w-0 flex-1 truncate">{command.description}</span> : null}
							</span>
							{active ? <CornerDownLeft aria-label="Press Enter or Tab to insert" className="size-3 shrink-0" /> : null}
						</li>
					);
				})}
			</ul>
		</div>
	);
}
