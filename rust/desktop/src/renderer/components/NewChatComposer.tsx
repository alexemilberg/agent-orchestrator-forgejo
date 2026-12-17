import { useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import type { TurnSettings } from "../../shared/bridge";
import { useModels } from "../hooks";
import { api } from "../lib/api";
import { harnessName, startSettings } from "../lib/composer-settings";
import { AgentModelPicker, PermissionPicker, PlanPill } from "./ComposerSettings";
import { useSlashMenu } from "./SlashCommandMenu";

/**
 * The first message of a new chat, with its agent, model, permissions and
 * plan mode. Used on the project page and in the new-chat dialog (Ctrl+N).
 * `catalogKey` changes when the agent's catalog may have changed (after a
 * chat starts), so it is read again.
 */
export function NewChatComposer({
	projectId,
	disabled = false,
	catalogKey,
	initialPrompt = "",
	autoFocus = false,
	onStarting,
	onStarted,
}: {
	projectId: string;
	disabled?: boolean;
	catalogKey: string;
	initialPrompt?: string;
	autoFocus?: boolean;
	onStarting?: (starting: boolean) => void;
	onStarted: (sessionId: string) => void;
}) {
	const [prompt, setPrompt] = useState(initialPrompt);
	const [starting, setStarting] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const [harness, setHarness] = useState("claude-code");
	const [settings, setSettings] = useState<TurnSettings>({});
	const catalog = useModels(null, catalogKey, true, harness);
	const changeSettings = (change: TurnSettings) => setSettings((s) => ({ ...s, ...change }));
	// Another agent has its own models and modes: start again from its defaults.
	const changeHarness = (next: string) => {
		setHarness(next);
		setSettings({});
	};
	const agentName = harnessName(harness);
	// What this agent last offered in the project: a new chat's agent has not reported its own yet.
	const area = useRef<HTMLTextAreaElement>(null);
	const slash = useSlashMenu({ text: prompt, setText: setPrompt, area, source: { agent: harness, projectId }, enabled: !disabled, placement: "below" });

	useEffect(() => {
		if (!autoFocus) return;
		const el = area.current;
		if (!el) return;
		el.focus();
		el.setSelectionRange(el.value.length, el.value.length);
	}, [autoFocus]);

	const busy = (next: boolean) => {
		setStarting(next);
		onStarting?.(next);
	};

	const start = async () => {
		const text = prompt.trim();
		if (!text || starting) return;
		busy(true);
		setError(null);
		const res = await api.createSession(projectId, text, startSettings(settings), harness);
		busy(false);
		if (res.ok) {
			setPrompt("");
			onStarted(res.data.session.id);
		} else {
			setError(res.error.message);
		}
	};

	return (
		<>
			<div className="relative flex flex-col gap-2 rounded-lg bg-card p-2 focus-within:ring-2 focus-within:ring-ring">
				{slash.menu}
				<textarea
					ref={area}
					rows={2}
					value={prompt}
					disabled={disabled}
					onChange={(e) => {
						setPrompt(e.target.value);
						slash.noteCaret();
					}}
					{...slash.textareaProps}
					onKeyDown={(e) => {
						if (slash.onKeyDown(e)) return;
						if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
							e.preventDefault();
							void start();
						}
					}}
					aria-label="First message"
					placeholder={disabled ? "The project's folder is missing." : `What should ${agentName} do in this project?`}
					className="resize-none bg-transparent px-1.5 py-1 text-body text-foreground outline-none placeholder:text-passive disabled:cursor-not-allowed"
				/>
				<div className="flex h-7 items-center justify-between gap-2">
					<AgentModelPicker
						harness={harness}
						onHarnessChange={changeHarness}
						catalog={catalog}
						settings={settings}
						onChange={changeSettings}
						disabled={disabled || starting}
					/>
					<div className="flex shrink-0 items-center gap-1">
						<PermissionPicker catalog={catalog} settings={settings} onChange={changeSettings} disabled={disabled || starting} />
						<PlanPill settings={settings} onChange={changeSettings} disabled={disabled || starting} />
						<Button size="sm" onClick={() => void start()} disabled={!prompt.trim() || starting || disabled}>
							{starting ? "Starting…" : "Start chat"}
						</Button>
					</div>
				</div>
				<span className="pl-1.5 text-caption text-passive">Each chat works on its own branch</span>
			</div>
			{error ? (
				<p role="alert" className="m-0 text-label text-destructive">
					{error}
				</p>
			) : null}
		</>
	);
}
