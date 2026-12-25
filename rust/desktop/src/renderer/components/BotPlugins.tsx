import { useId, useState } from "react";
import { CalendarDays, CalendarSearch, CircleAlert, CodeXml, GitBranch, Mail, Plug, Server, type LucideIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { BotPluginsState } from "../hooks";
import { api } from "../lib/api";
import type { Bot, BotPlugin } from "../lib/bots";
import { cn } from "../lib/utils";

const ICONS: Record<string, LucideIcon> = { github: CodeXml, forgejo: GitBranch, calendar: CalendarDays, calendarlink: CalendarSearch, email: Mail, ssh: Server };

/** What a bot can use besides the web and its files, to add, set up and remove. */
export function BotPlugins({ bot, state }: { bot: Bot; state: BotPluginsState }) {
	const { plugins, error, refresh } = state;
	return (
		<div className="flex flex-col gap-3">
			<p className="m-0 text-label text-muted-foreground">What {bot.name} can use besides the web and its own files. Only this bot gets what you add here.</p>
			{error ? (
				<p role="alert" className="m-0 text-label text-destructive">
					{error}
				</p>
			) : null}
			<ul className="m-0 flex list-none flex-col gap-4 p-0">
				{plugins?.map((plugin) => (
					<PluginRow key={plugin.id} bot={bot} plugin={plugin} onChanged={refresh} />
				))}
			</ul>
		</div>
	);
}

function PluginRow({ bot, plugin, onChanged }: { bot: Bot; plugin: BotPlugin; onChanged: () => void }) {
	const id = useId();
	const Icon = ICONS[plugin.id] ?? Plug;
	/** Set while its fields are open: to add it, or to change what was filled in. */
	const [draft, setDraft] = useState<Record<string, string> | null>(null);
	const [busy, setBusy] = useState(false);
	const [failed, setFailed] = useState<string | null>(null);

	const act = async (run: () => Promise<{ ok: true } | { ok: false; error: { message: string } }>) => {
		setBusy(true);
		setFailed(null);
		const res = await run();
		setBusy(false);
		if (res.ok) setDraft(null);
		else setFailed(res.error.message);
		onChanged();
	};
	const save = (settings: Record<string, string>) => act(() => api.putBotPlugin(bot.id, plugin.id, settings));
	const open = () => setDraft(Object.fromEntries(plugin.fields.map((f) => [f.id, plugin.settings?.[f.id] ?? ""])));

	const problem = failed ? (
		<p role="alert" ref={(el) => el?.scrollIntoView({ block: "center" })} className={cn("m-0 text-label text-destructive", !draft && "pl-10.5")}>
			{failed}
		</p>
	) : null;

	return (
		<li className="flex flex-col gap-2.5">
			<div className="flex items-start gap-2.5">
				<span aria-hidden className="grid size-8 shrink-0 place-items-center rounded-md bg-interactive-active text-muted-foreground">
					<Icon size={16} />
				</span>
				<span className="flex min-w-0 flex-1 flex-col">
					<span className="text-control font-medium">{plugin.name}</span>
					<span className="text-label text-muted-foreground">{plugin.about}</span>
				</span>
				{draft ? null : plugin.added ? (
					<span className="flex shrink-0 gap-1">
						{plugin.fields.length > 0 ? (
							<Button variant="quiet" size="sm" aria-label={`Set up ${plugin.name}`} onClick={open}>
								Set up
							</Button>
						) : null}
						<Button variant="quiet" size="sm" aria-label={`Remove ${plugin.name}`} disabled={busy} onClick={() => void act(() => api.deleteBotPlugin(bot.id, plugin.id))}>
							Remove
						</Button>
					</span>
				) : (
					<Button variant="secondary" size="sm" aria-label={`Add ${plugin.name}`} disabled={busy} onClick={() => (plugin.fields.length > 0 ? open() : void save({}))}>
						Add
					</Button>
				)}
			</div>
			{plugin.problem ? (
				<p className="m-0 flex items-start gap-1.5 pl-10.5 text-label text-muted-foreground">
					<CircleAlert aria-hidden size={14} className="mt-0.5 shrink-0 text-(--color-status-in-review)" />
					{plugin.problem}
				</p>
			) : null}
			{!draft && plugin.added
				? plugin.fields.map((f) =>
						plugin.settings?.[f.id] ? (
							<p key={f.id} className="m-0 pl-10.5 text-label break-words text-muted-foreground">
								{f.label}: <span className="text-foreground">{plugin.settings[f.id]}</span>
							</p>
						) : null,
					)
				: null}
			{draft ? (
				<form
					className="flex flex-col gap-3 pl-10.5"
					onSubmit={(e) => {
						e.preventDefault();
						void save(draft);
					}}
				>
					{plugin.fields.map((f, i) => (
						<div key={f.id} className="flex flex-col gap-1.5">
							<label htmlFor={`${id}-${f.id}`} className="text-label text-muted-foreground">
								{f.label}
							</label>
							<Input
								id={`${id}-${f.id}`}
								aria-describedby={`${id}-${f.id}-help`}
								type={f.secret ? "password" : "text"}
								autoComplete="off"
								autoFocus={i === 0}
								spellCheck={false}
								value={draft[f.id] ?? ""}
								placeholder={f.secret && plugin.added ? "Saved. Leave empty to keep it." : f.placeholder}
								onChange={(e) => setDraft({ ...draft, [f.id]: e.target.value })}
							/>
							<span id={`${id}-${f.id}-help`} className="text-caption text-muted-foreground">
								{f.help}
							</span>
						</div>
					))}
					{problem}
					<div className="flex justify-end gap-2">
						<Button
							type="button"
							variant="ghost"
							size="sm"
							onClick={() => {
								setDraft(null);
								setFailed(null);
							}}
						>
							Cancel
						</Button>
						<Button type="submit" size="sm" disabled={busy}>
							{plugin.added ? "Save" : `Add ${plugin.name}`}
						</Button>
					</div>
				</form>
			) : null}
			{draft ? null : problem}
		</li>
	);
}
