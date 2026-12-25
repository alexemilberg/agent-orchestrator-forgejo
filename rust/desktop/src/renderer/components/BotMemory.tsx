import { useState } from "react";
import { Pencil, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { BotMemoriesState } from "../hooks";
import { api } from "../lib/api";
import { MAX_BOT_MEMORY, type Bot, type BotMemory } from "../lib/bots";

/** What a bot remembers, to read, correct, add to and remove. Each change is saved at once. */
export function BotMemories({ bot, state }: { bot: Bot; state: BotMemoriesState }) {
	const { memories, error, refresh } = state;
	const [adding, setAdding] = useState("");
	const [editing, setEditing] = useState<number | null>(null);
	const [busy, setBusy] = useState(false);
	const [failed, setFailed] = useState<string | null>(null);

	const act = async (run: () => Promise<{ ok: true } | { ok: false; error: { message: string } }>): Promise<boolean> => {
		if (busy) return false;
		setBusy(true);
		setFailed(null);
		const res = await run();
		setBusy(false);
		if (!res.ok) setFailed(res.error.message);
		refresh();
		return res.ok;
	};

	return (
		<div className="flex flex-col gap-3">
			<p className="m-0 text-label text-muted-foreground">{bot.name} keeps what matters for later here, and knows it in every conversation and task.</p>
			<form
				className="flex gap-2"
				onSubmit={(e) => {
					e.preventDefault();
					const text = adding.trim();
					if (text) void act(() => api.addBotMemory(bot.id, text)).then((ok) => ok && setAdding(""));
				}}
			>
				<Input aria-label="Something to remember" maxLength={MAX_BOT_MEMORY} value={adding} onChange={(e) => setAdding(e.target.value)} placeholder="Something to remember" className="min-w-0 flex-1" />
				<Button type="submit" variant="secondary" disabled={!adding.trim() || busy}>
					Add
				</Button>
			</form>
			{failed ?? error ? (
				<p role="alert" className="m-0 text-label text-destructive">
					{failed ?? error}
				</p>
			) : null}
			{memories?.length === 0 ? <p className="m-0 text-label text-passive">Nothing yet.</p> : null}
			{memories?.length ? (
				<ul className="m-0 -mx-1.5 flex max-h-80 list-none flex-col overflow-y-auto p-0">
					{memories.map((memory) => (
						<MemoryRow
							key={memory.id}
							memory={memory}
							editing={editing === memory.id}
							busy={busy}
							onEdit={(on) => setEditing(on ? memory.id : null)}
							onSave={(text) => void act(() => api.updateBotMemory(bot.id, memory.id, text)).then((ok) => ok && setEditing(null))}
							onDelete={() => void act(() => api.deleteBotMemory(bot.id, memory.id))}
						/>
					))}
				</ul>
			) : null}
		</div>
	);
}

function MemoryRow({ memory, editing, busy, onEdit, onSave, onDelete }: { memory: BotMemory; editing: boolean; busy: boolean; onEdit: (on: boolean) => void; onSave: (text: string) => void; onDelete: () => void }) {
	const [text, setText] = useState(memory.text);
	if (editing) {
		return (
			<li className="px-1.5 py-1">
				<form
					className="flex gap-2"
					onSubmit={(e) => {
						e.preventDefault();
						if (!text.trim()) return;
						if (text.trim() === memory.text) onEdit(false);
						else onSave(text.trim());
					}}
				>
					<Input
						autoFocus
						aria-label="Memory"
						maxLength={MAX_BOT_MEMORY}
						value={text}
						onChange={(e) => setText(e.target.value)}
						onKeyDown={(e) => {
							if (e.key !== "Escape") return;
							// Leaves the row, not the dialog.
							e.stopPropagation();
							e.nativeEvent.stopImmediatePropagation();
							onEdit(false);
						}}
						className="min-w-0 flex-1"
					/>
					<Button type="submit" variant="secondary" disabled={!text.trim() || busy}>
						Save
					</Button>
				</form>
			</li>
		);
	}
	return (
		<li className="group/memory flex items-start gap-1 rounded-md py-1 pr-1 pl-1.5 hover:bg-interactive-hover">
			<span className="min-w-0 flex-1 py-0.5 text-control break-words">{memory.text}</span>
			<span className="flex shrink-0 opacity-0 group-focus-within/memory:opacity-100 group-hover/memory:opacity-100">
				<Button
					variant="quiet"
					size="icon-xs"
					aria-label={`Edit: ${memory.text}`}
					title="Edit"
					onClick={() => {
						setText(memory.text);
						onEdit(true);
					}}
				>
					<Pencil />
				</Button>
				<Button variant="quiet" size="icon-xs" aria-label={`Forget: ${memory.text}`} title="Forget" disabled={busy} onClick={onDelete}>
					<Trash2 />
				</Button>
			</span>
		</li>
	);
}
