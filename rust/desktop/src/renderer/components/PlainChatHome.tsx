import { useEffect, useRef, useState } from "react";
import { ArrowUp, LoaderCircle } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select";
import type { TurnSettings } from "../../shared/bridge";
import { useModelsState, type Daemons } from "../hooks";
import { api } from "../lib/api";
import { AgentModelPicker } from "./ComposerSettings";
import { Page } from "./PageLayout";

const DAEMON_KEY = "orc.chat.daemon";

/** The computer plain chats were last started on (also a new plain-chat schedule's default). */
export function storedDaemon(): string | null {
	try {
		return localStorage.getItem(DAEMON_KEY);
	} catch {
		return null;
	}
}

export function storeDaemon(id: string): void {
	try {
		localStorage.setItem(DAEMON_KEY, id);
	} catch {
		// Storage can be unavailable; the choice then lasts until the page reloads.
	}
}

/**
 * Chat mode's start page: the first message of a plain chat, and the
 * computer it runs on and is kept on (this one or a server). The last
 * computer picked is offered first next time.
 */
export function PlainChatHome({ daemons, onStarted }: { daemons: Daemons; onStarted: (sessionId: string) => void }) {
	const ready = (daemons ?? []).filter((d) => d.state.phase === "ready");
	const [picked, setPicked] = useState<string | null>(storedDaemon);
	// The computer picked last, while it is up; else the first one that is.
	const daemonId = ready.find((d) => d.id === picked)?.id ?? ready[0]?.id ?? null;
	const [prompt, setPrompt] = useState("");
	const [settings, setSettings] = useState<TurnSettings>({});
	const [starting, setStarting] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const { catalog } = useModelsState({ daemonId: daemonId ?? "", agent: "claude-code" }, daemonId ?? "", daemonId !== null);
	const area = useRef<HTMLTextAreaElement>(null);
	useEffect(() => area.current?.focus(), []);
	// Another computer has its own models: start from its default.
	useEffect(() => setSettings({}), [daemonId]);

	const start = async () => {
		const text = prompt.trim();
		if (!text || starting || !daemonId) return;
		setStarting(true);
		setError(null);
		const res = await api.createPlainChat(daemonId, text, settings.model ? { model: settings.model } : {});
		setStarting(false);
		if (res.ok) {
			setPrompt("");
			onStarted(res.data.session.id);
		} else setError(res.error.message);
	};

	return (
		<Page title="New chat">
			<section className="mx-auto flex w-full max-w-[720px] flex-col gap-3 pt-[12vh]">
				<h1 className="m-0 text-heading-sm font-semibold">What's on your mind?</h1>
				<div className="relative flex flex-col gap-2 rounded-lg bg-card p-2 focus-within:ring-2 focus-within:ring-ring">
					<textarea
						ref={area}
						rows={3}
						value={prompt}
						disabled={!daemonId}
						onChange={(e) => setPrompt(e.target.value)}
						onKeyDown={(e) => {
							if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
								e.preventDefault();
								void start();
							}
						}}
						aria-label="First message"
						placeholder={daemonId ? "Ask anything" : "No computer is connected."}
						className="resize-none bg-transparent px-1.5 py-1 text-body text-foreground outline-none placeholder:text-passive disabled:cursor-not-allowed"
					/>
					<div className="flex h-7 items-center justify-between gap-2">
						<AgentModelPicker catalog={catalog} settings={settings} onChange={(change) => setSettings((s) => ({ ...s, ...change }))} disabled={!daemonId || starting} />
						<div className="flex min-w-0 items-center gap-1.5">
							{ready.length > 1 ? (
								<Select
									label="Kept on"
									value={daemonId}
									options={ready.map((d) => ({ value: d.id, label: d.label }))}
									disabled={starting}
									onValueChange={(id) => {
										setPicked(id);
										storeDaemon(id);
									}}
								/>
							) : null}
							<Button size="icon-sm" aria-label="Start chat" title="Start chat (Enter)" onClick={() => void start()} disabled={!prompt.trim() || starting || !daemonId}>
								{starting ? <LoaderCircle className="animate-spin motion-reduce:animate-none" /> : <ArrowUp />}
							</Button>
						</div>
					</div>
				</div>
				<p className="m-0 pl-1.5 text-caption text-passive">
					A plain chat: Claude can search and read the web, nothing else.
					{ready.length > 1 && daemonId ? ` Kept on ${ready.find((d) => d.id === daemonId)?.label}.` : ""}
				</p>
				{error ? (
					<p role="alert" className="m-0 text-label text-destructive">
						{error}
					</p>
				) : null}
			</section>
		</Page>
	);
}
