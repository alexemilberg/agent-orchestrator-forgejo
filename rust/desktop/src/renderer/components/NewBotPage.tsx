import { useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Pressable } from "@/components/ui/pressable";
import { Select } from "@/components/ui/select";
import type { DaemonInfo } from "../../shared/bridge";
import { api } from "../lib/api";
import { BOT_SUGGESTIONS, MAX_BOT_INSTRUCTIONS, MAX_BOT_NAME, MAX_BOT_ROLE, selectBot, type BotLook } from "../lib/bots";
import { BotAvatar } from "./BotAvatar";
import { botTextareaClass, LookPicker } from "./BotFields";
import { Page } from "./PageLayout";
import { storedDaemon, storeDaemon } from "./PlainChatHome";

/** Bots mode's start page: a new bot's face, name and job. `daemons` are the computers it can live on. */
export function NewBotPage({ daemons }: { daemons: DaemonInfo[] }) {
	const [picked, setPicked] = useState<string | null>(storedDaemon);
	// The computer picked last, while it is up; else the first one that is.
	const daemonId = daemons.find((d) => d.id === picked)?.id ?? daemons[0]?.id ?? null;
	const [instructions, setInstructions] = useState("");
	const [creating, setCreating] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const [look, setLook] = useState<BotLook>({ color: "blue", shape: "circle" });
	const [name, setName] = useState("");
	const [role, setRole] = useState("");
	const nameId = useId();
	const create = async () => {
		if (!name.trim() || !daemonId || creating) return;
		setCreating(true);
		setError(null);
		const res = await api.createBot(daemonId, { name, role, instructions, ...look });
		setCreating(false);
		if (res.ok) selectBot(res.data.bot.id);
		else setError(res.error.message);
	};
	return (
		<Page title="New bot" fill>
			<div className="flex min-h-0 flex-1 flex-col overflow-y-auto px-6 py-8">
				<form
					className="m-auto flex w-full max-w-[360px] flex-col items-center gap-5"
					onSubmit={(e) => {
						e.preventDefault();
						void create();
					}}
				>
					<BotAvatar look={look} size={96} lively />
					<LookPicker look={look} onChange={setLook} />
					<div className="flex w-full flex-col gap-1.5">
						<label htmlFor={nameId} className="text-label text-muted-foreground">
							Name
						</label>
						<Input id={nameId} autoFocus maxLength={MAX_BOT_NAME} value={name} onChange={(e) => setName(e.target.value)} placeholder="What to call it" />
					</div>
					<div className="flex w-full flex-col gap-1.5">
						<label htmlFor={`${nameId}-role`} className="text-label text-muted-foreground">
							Job
						</label>
						<Input id={`${nameId}-role`} maxLength={MAX_BOT_ROLE} value={role} onChange={(e) => setRole(e.target.value)} placeholder="What it does, in a few words" />
					</div>
					<div className="flex w-full flex-col gap-1.5">
						<label htmlFor={`${nameId}-how`} className="text-label text-muted-foreground">
							Instructions (optional)
						</label>
						<textarea
							id={`${nameId}-how`}
							rows={3}
							maxLength={MAX_BOT_INSTRUCTIONS}
							value={instructions}
							onChange={(e) => setInstructions(e.target.value)}
							placeholder="How it should work. You can change this later."
							className={botTextareaClass}
						/>
					</div>
					{daemons.length > 1 ? (
						<Select
							label="Lives on"
							value={daemonId}
							options={daemons.map((d) => ({ value: d.id, label: d.label }))}
							disabled={creating}
							onValueChange={(id) => {
								setPicked(id);
								storeDaemon(id);
							}}
						/>
					) : null}
					<Button type="submit" disabled={!name.trim() || !daemonId || creating} title={name.trim() ? undefined : "Give the bot a name first"}>
						{creating ? "Creating…" : "Create bot"}
					</Button>
					{error || !daemonId ? (
						<p role="alert" className="m-0 text-label text-destructive">
							{error ?? "No connected computer can run bots. Update orc there first."}
						</p>
					) : null}
				</form>

				<section aria-labelledby={`${nameId}-ideas`} className="mx-auto mt-8 flex w-full max-w-[720px] shrink-0 flex-col gap-2">
					<h2 id={`${nameId}-ideas`} className="m-0 px-3 text-label font-normal text-muted-foreground">
						Suggestions
					</h2>
					<div className="grid grid-cols-[repeat(auto-fit,minmax(260px,1fr))] gap-2">
						{BOT_SUGGESTIONS.map((s) => (
							<Pressable
								key={s.name}
								onClick={() => {
									setLook(s.look);
									setName(s.name);
									setRole(s.role);
									setInstructions(s.instructions);
								}}
								className="flex items-center gap-3 rounded-lg bg-card p-3 hover:bg-secondary"
							>
								<BotAvatar look={s.look} size={36} />
								<span className="flex min-w-0 flex-col gap-0.5">
									<span className="text-control font-medium">{s.name}</span>
									<span className="text-label text-muted-foreground">{s.description}</span>
								</span>
							</Pressable>
						))}
					</div>
				</section>
			</div>
		</Page>
	);
}
