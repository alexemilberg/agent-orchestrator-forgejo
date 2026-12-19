import { useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { TurnSettings } from "../../shared/bridge";
import { useModelsState } from "../hooks";

/** How long a new chat waits for its agent's modes before starting without them. */
const CATALOG_WAIT_MS = 2500;
import { daemonOf } from "../../shared/daemon-ids";
import { api } from "../lib/api";
import { BUILT_IN_DEFAULTS, fitDefaults, useChatDefaults } from "../lib/chat-defaults";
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
	variant = "card",
	onStarting,
	onStarted,
}: {
	/** `card` on a page; `command` inside the Cmd+K surface (the new-chat dialog). */
	variant?: "card" | "command";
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
	// What was picked for this chat; the rest comes from the default conversation mode (Settings → Chats).
	const [picked, setPicked] = useState<TurnSettings>({});
	// Another project may be on another daemon, with other modes: its chat starts from the defaults.
	const [pickedFor, setPickedFor] = useState(projectId);
	if (pickedFor !== projectId) {
		setPickedFor(projectId);
		setPicked({});
	}
	// The project's daemon: the chat runs where the project is. Only this agent's catalog, never the last one's.
	const { catalog, settled } = useModelsState({ daemonId: daemonOf(projectId), agent: harness }, catalogKey, true);
	const defaults = useChatDefaults();
	// With a default mode set, wait a moment for the agent's choices before starting, so the chat starts in it.
	const hasDefault = defaults.approvalMode !== BUILT_IN_DEFAULTS.approvalMode || defaults.planMode !== BUILT_IN_DEFAULTS.planMode;
	const source = `${projectId}\n${harness}`;
	const [gaveUpOn, setGaveUpOn] = useState<string | null>(null);
	const pending = hasDefault && !settled && gaveUpOn !== source;
	useEffect(() => {
		if (!pending) return;
		const timer = setTimeout(() => setGaveUpOn(source), CATALOG_WAIT_MS);
		return () => clearTimeout(timer);
	}, [pending, source]);
	// Once the read has answered (or the wait is over) without a catalog, fit to
	// the fallback modes the permission picker shows in its place.
	const choices = settled || gaveUpOn === source ? (catalog?.permissionModes ?? []) : null;
	const settings: TurnSettings = { ...fitDefaults(defaults, choices), ...picked };
	const changeSettings = (change: TurnSettings) => setPicked((s) => ({ ...s, ...change }));
	// Another agent has its own models and modes: start again from its defaults.
	const changeHarness = (next: string) => {
		setHarness(next);
		setPicked({});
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
		if (!text || starting || pending) return;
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

	const textarea = (className: string, rows: number) => (
		<textarea
			ref={area}
			rows={rows}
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
			className={cn("resize-none bg-transparent outline-none disabled:cursor-not-allowed", className)}
		/>
	);

	const controls = (
		<>
			<AgentModelPicker harness={harness} onHarnessChange={changeHarness} catalog={catalog} settings={settings} onChange={changeSettings} disabled={disabled || starting} />
			<div className="flex shrink-0 items-center gap-1">
				<PermissionPicker catalog={catalog} settings={settings} onChange={changeSettings} disabled={disabled || starting || pending} />
				<PlanPill settings={settings} onChange={changeSettings} disabled={disabled || starting || pending} />
				<Button size="sm" onClick={() => void start()} disabled={!prompt.trim() || starting || pending || disabled}>
					{starting ? "Starting…" : pending ? "Loading…" : "Start chat"}
				</Button>
			</div>
		</>
	);

	if (variant === "command") {
		// Inside the Cmd+K surface: no card of its own, the surface's padding and type, and its footer of key hints.
		return (
			<>
				<div className="relative">
					{slash.menu}
					{textarea("block w-full px-(--size-command-pad-x) pt-3 pb-2 text-(length:--font-size-command-input) text-(--color-text-command-item) placeholder:text-(--color-text-command-placeholder)", 3)}
				</div>
				<div className="flex h-10 items-center justify-between gap-2 px-(--size-command-item-inset)">{controls}</div>
				{error ? (
					<p role="alert" className="m-0 px-(--size-command-pad-x) pb-2 text-label text-destructive">
						{error}
					</p>
				) : null}
				<div className="flex items-center gap-3 border-t border-border px-(--size-command-pad-x) py-1.5 text-caption text-(--color-text-command-muted)">
					<span className="flex-1">Enter to start · Shift+Enter for a new line · Esc to close</span>
					<span>Each chat works on its own branch</span>
				</div>
			</>
		);
	}

	return (
		<>
			<div className="relative flex flex-col gap-2 rounded-lg bg-card p-2 focus-within:ring-2 focus-within:ring-ring">
				{slash.menu}
				{textarea("px-1.5 py-1 text-body text-foreground placeholder:text-passive", 2)}
				<div className="flex h-7 items-center justify-between gap-2">{controls}</div>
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
