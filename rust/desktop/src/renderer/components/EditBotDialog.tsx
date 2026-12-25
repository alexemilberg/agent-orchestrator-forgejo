import { useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { api } from "../lib/api";
import { botLook, MAX_BOT_INSTRUCTIONS, MAX_BOT_NAME, MAX_BOT_ROLE, type Bot } from "../lib/bots";
import { BotAvatar } from "./BotAvatar";
import { botTextareaClass, LookPicker } from "./BotFields";

/** A bot's face, name, job and instructions; open while `bot` is set. */
export function EditBotDialog({ bot, onClose }: { bot: Bot | null; onClose: () => void }) {
	return (
		<Dialog open={bot !== null} onOpenChange={(open) => (open ? undefined : onClose())}>
			<DialogContent className="max-h-[calc(100vh-4rem)] max-w-md overflow-y-auto" aria-describedby={undefined}>
				<DialogHeader>
					<DialogTitle className="text-subtitle">Bot details</DialogTitle>
				</DialogHeader>
				{/* Keyed: another bot starts from its own texts. */}
				{bot ? <Fields key={bot.id} bot={bot} onClose={onClose} /> : null}
			</DialogContent>
		</Dialog>
	);
}

function Fields({ bot, onClose }: { bot: Bot; onClose: () => void }) {
	const id = useId();
	const [look, setLook] = useState(() => botLook(bot));
	const [name, setName] = useState(bot.name);
	const [role, setRole] = useState(bot.role);
	const [instructions, setInstructions] = useState(bot.instructions);
	const [saving, setSaving] = useState(false);
	const [error, setError] = useState<string | null>(null);

	const save = async () => {
		if (!name.trim() || saving) return;
		setSaving(true);
		setError(null);
		const res = await api.updateBot(bot.id, { name: name.trim(), role: role.trim(), instructions: instructions.trim(), ...look });
		setSaving(false);
		if (res.ok) onClose();
		else setError(res.error.message);
	};

	return (
		<form
			className="flex flex-col gap-4"
			onSubmit={(e) => {
				e.preventDefault();
				void save();
			}}
		>
			<div className="flex flex-col items-center gap-3">
				<BotAvatar look={look} size={72} lively />
				<LookPicker look={look} onChange={setLook} />
			</div>
			<div className="flex flex-col gap-1.5">
				<label htmlFor={id} className="text-label text-muted-foreground">
					Name
				</label>
				<Input id={id} maxLength={MAX_BOT_NAME} value={name} onChange={(e) => setName(e.target.value)} placeholder="What to call it" />
			</div>
			<div className="flex flex-col gap-1.5">
				<label htmlFor={`${id}-role`} className="text-label text-muted-foreground">
					Job
				</label>
				<Input id={`${id}-role`} maxLength={MAX_BOT_ROLE} value={role} onChange={(e) => setRole(e.target.value)} placeholder="What it does, in a few words" />
			</div>
			<div className="flex flex-col gap-1.5">
				<label htmlFor={`${id}-how`} className="text-label text-muted-foreground">
					Instructions
				</label>
				<textarea
					id={`${id}-how`}
					rows={7}
					maxLength={MAX_BOT_INSTRUCTIONS}
					value={instructions}
					onChange={(e) => setInstructions(e.target.value)}
					placeholder="How it should work: what to look at, what to leave out, how to answer."
					className={botTextareaClass}
				/>
			</div>
			{error ? (
				<p role="alert" className="m-0 text-label text-destructive">
					{error}
				</p>
			) : null}
			<DialogFooter className="flex-row justify-end">
				<DialogClose asChild>
					<Button variant="ghost">Cancel</Button>
				</DialogClose>
				<Button type="submit" disabled={!name.trim() || saving} title={name.trim() ? undefined : "The bot needs a name"}>
					{saving ? "Saving…" : "Save"}
				</Button>
			</DialogFooter>
		</form>
	);
}
