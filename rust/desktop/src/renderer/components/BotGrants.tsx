import { useState } from "react";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { BotGrantsState } from "../hooks";
import { api } from "../lib/api";
import { toolLabel, type Bot } from "../lib/bots";

/** What a bot may do without asking, because the user once chose Always allow. */
export function BotGrants({ bot, state }: { bot: Bot; state: BotGrantsState }) {
	const { grants, error, refresh } = state;
	const [failed, setFailed] = useState<string | null>(null);
	const revoke = async (tool: string) => {
		setFailed(null);
		const res = await api.revokeBotGrant(bot.id, tool);
		if (!res.ok) setFailed(res.error.message);
		refresh();
	};
	return (
		<div className="flex flex-col gap-3">
			<p className="m-0 text-label text-muted-foreground">{bot.name} asks before it changes anything outside orc and, once it has a plugin, before it opens a web page that neither you nor a search gave it. What you answered with Always allow is listed here.</p>
			{failed ?? error ? (
				<p role="alert" className="m-0 text-label text-destructive">
					{failed ?? error}
				</p>
			) : null}
			{grants?.length === 0 ? <p className="m-0 text-label text-passive">Nothing is always allowed.</p> : null}
			{grants?.length ? (
				<ul className="m-0 -mx-1.5 flex max-h-80 list-none flex-col overflow-y-auto p-0">
					{grants.map(({ tool }) => (
						<li key={tool} className="flex items-center gap-1 rounded-md py-1 pr-1 pl-1.5 hover:bg-interactive-hover">
							<span className="min-w-0 flex-1 truncate text-control">{toolLabel(tool)}</span>
							<Button variant="quiet" size="icon-xs" aria-label={`Ask again before: ${toolLabel(tool)}`} title="Ask again" onClick={() => void revoke(tool)}>
								<X />
							</Button>
						</li>
					))}
				</ul>
			) : null}
		</div>
	);
}
