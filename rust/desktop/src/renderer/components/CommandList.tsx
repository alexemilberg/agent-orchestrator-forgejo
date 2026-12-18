import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Search, type LucideIcon } from "lucide-react";
import { cn } from "@/lib/utils";
import type { SessionView } from "../../shared/bridge";
import { keepActive } from "../lib/palette";
import { SessionGlyph } from "./SessionStatus";

/**
 * The Cmd+K surface (DESIGN.md), for DialogContent: glass over the app, and no
 * animation, since it opens by keyboard many times a day. Shared by the
 * command palette and the new-chat project picker.
 */
export const COMMAND_SURFACE = cn(
	"top-(--size-command-palette-top) w-[min(var(--size-command-palette),calc(100vw-2rem))] max-w-none translate-y-0 gap-0 overflow-hidden p-0",
	"rounded-(--radius-command-palette) border-(--color-border-command-palette) bg-(--color-bg-command-palette) shadow-(--shadow-command-palette) backdrop-blur-(--blur-overlay-glass)",
	"[@media(prefers-reduced-transparency:reduce)]:bg-overlay [@media(prefers-reduced-transparency:reduce)]:backdrop-blur-none",
	"data-[state=open]:animate-none data-[state=closed]:animate-none",
);

export interface CommandItem {
	/** Stable across refreshes, so the highlighted row stays put. */
	id: string;
	label: string;
	icon?: LucideIcon;
	/** A chat: its status glyph leads the row. */
	session?: SessionView;
	/** Muted, at the row's end: a chat's project and state, a project's folder. */
	hint?: string;
	shortcut?: string;
}

/**
 * A search field over a list the keyboard drives: ↑↓ move the highlight
 * (which follows its entry by id across refreshes), Enter or a click runs it.
 * `items` are already filtered by `query`.
 */
export function CommandList<T extends CommandItem>({
	items,
	query,
	onQueryChange,
	onRun,
	placeholder,
	label,
	header,
	empty = "Nothing matches.",
	footer,
}: {
	items: T[];
	query: string;
	onQueryChange: (query: string) => void;
	onRun: (item: T) => void;
	placeholder: string;
	/** Names the list for screen readers. */
	label: string;
	/** A group heading to show above the row, if any. */
	header?: (item: T, index: number) => string | null;
	empty?: string;
	footer?: ReactNode;
}) {
	const [activeId, setActiveId] = useState<string | null>(null);
	const listId = useId();
	const listRef = useRef<HTMLDivElement>(null);
	const active = keepActive(items, activeId);
	const activeIndex = items.findIndex((i) => i.id === active);

	useEffect(() => {
		if (active) listRef.current?.querySelector(`[data-id="${CSS.escape(active)}"]`)?.scrollIntoView({ block: "nearest" });
	}, [active]);

	const onKeyDown = (e: React.KeyboardEvent) => {
		if (e.nativeEvent.isComposing || items.length === 0) return;
		const move = (to: number) => {
			e.preventDefault();
			setActiveId(items[(to + items.length) % items.length].id);
		};
		if (e.key === "ArrowDown") move(activeIndex + 1);
		else if (e.key === "ArrowUp") move(activeIndex - 1);
		else if (e.key === "Home" && e.ctrlKey) move(0);
		else if (e.key === "End" && e.ctrlKey) move(items.length - 1);
		else if (e.key === "Enter") {
			e.preventDefault();
			const item = items[activeIndex];
			if (item) onRun(item);
		}
	};

	return (
		<>
			<div className="flex items-center gap-2.5 border-b border-border px-(--size-command-pad-x)">
				<Search aria-hidden size={16} className="shrink-0 text-(--color-text-command-muted)" />
				<input
					autoFocus
					value={query}
					onChange={(e) => {
						onQueryChange(e.target.value);
						setActiveId(null);
					}}
					onKeyDown={onKeyDown}
					role="combobox"
					aria-expanded
					aria-controls={listId}
					aria-activedescendant={active ? `${listId}-${active}` : undefined}
					placeholder={placeholder}
					className="h-12 min-w-0 flex-1 bg-transparent text-(length:--font-size-command-input) text-(--color-text-command-item) outline-none placeholder:text-(--color-text-command-placeholder)"
				/>
			</div>
			<div
				ref={listRef}
				id={listId}
				role="listbox"
				aria-label={label}
				className="max-h-[min(var(--size-command-palette-list-max),var(--size-command-palette-list-vh))] overflow-y-auto p-(--size-command-item-inset)"
			>
				{items.map((item, i) => {
					const heading = header?.(item, i);
					return (
						<div key={item.id} role="presentation">
							{heading ? <div className="px-2 pt-2 pb-1 text-caption text-(--color-text-command-muted)">{heading}</div> : null}
							<CommandRow id={`${listId}-${item.id}`} item={item} active={item.id === active} onHover={() => setActiveId(item.id)} onRun={() => onRun(item)} />
						</div>
					);
				})}
				{items.length === 0 ? <p className="m-0 px-2 py-3 text-label text-muted-foreground">{empty}</p> : null}
			</div>
			{footer ? (
				<div className="flex items-center gap-3 border-t border-border px-(--size-command-pad-x) py-1.5 text-caption text-(--color-text-command-muted)">{footer}</div>
			) : null}
		</>
	);
}

function CommandRow({ id, item, active, onHover, onRun }: { id: string; item: CommandItem; active: boolean; onHover: () => void; onRun: () => void }) {
	const Icon = item.icon;
	let lead: ReactNode = null;
	if (item.session) lead = <SessionGlyph session={item.session} />;
	else if (Icon) lead = <Icon aria-hidden size={14} className="shrink-0 text-(--color-text-command-muted)" />;
	return (
		<div
			id={id}
			data-id={item.id}
			role="option"
			aria-selected={active}
			// The pointer takes the highlight only when it moves, not when the list scrolls under it.
			onMouseMove={active ? undefined : onHover}
			onClick={onRun}
			className={cn(
				"flex h-8 cursor-default items-center gap-2.5 rounded-(--radius-command-item) pr-2 pl-(--size-command-item-pad-l) text-control text-(--color-text-command-item)",
				active && "bg-(--color-bg-command-item-active)",
			)}
		>
			<span className="flex w-3.5 shrink-0 justify-center">{lead}</span>
			<span className="min-w-0 flex-1 truncate">{item.label}</span>
			{item.hint ? <span className="max-w-(--size-command-subtitle-max) shrink-0 truncate text-caption text-(--color-text-command-muted)">{item.hint}</span> : null}
			{item.shortcut ? <kbd className="shrink-0 font-sans text-caption text-(--color-text-command-muted)">{item.shortcut}</kbd> : null}
		</div>
	);
}
