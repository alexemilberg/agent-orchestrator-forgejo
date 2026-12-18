import { useEffect, useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select } from "@/components/ui/select";
import type { ConnectionView, DaemonState } from "../../shared/bridge";
import { getBridge } from "../bridge";
import { useDaemonState } from "../hooks";
import { SettingsGroup, SettingsRow } from "./SettingsDialog";

type Mode = "local" | "remote";

/** One line on where the app is connected now. */
export function connectionSummary(state: DaemonState): string {
	const where = state.remote ? "the server" : "this computer's daemon";
	switch (state.phase) {
		case "starting":
			return state.remote ? `Connecting to ${state.remote.url}…` : "Starting this computer's daemon…";
		case "ready":
			return `Connected to ${state.remote ? state.address : where}, orc ${state.version}.`;
		case "failed":
			return state.message;
	}
}

/**
 * Settings → Server: run chats with this computer's own daemon, or with an
 * `orcd` on another machine (its address and this computer's device token,
 * from `orcd token create`). A server is used only once it answers with the
 * token; switching stops this computer's daemon and its chats.
 */
export function ServerSection() {
	const daemon = useDaemonState();
	const [view, setView] = useState<ConnectionView | null>(null);
	const [mode, setMode] = useState<Mode>("local");
	const [url, setUrl] = useState("");
	const [token, setToken] = useState("");
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<{ message: string; detail?: string } | null>(null);
	const urlId = useId();
	const tokenId = useId();

	const load = async () => {
		const next = await getBridge().getConnection();
		setView(next);
		setMode(next.mode);
		setUrl(next.server?.url ?? "");
	};
	useEffect(() => {
		void load();
	}, []);

	const locked = view?.fromEnv === true;
	const savedSameServer = view?.server?.hasToken === true && view.server.url === url.trim();

	const switchToLocal = async () => {
		setBusy(true);
		setError(null);
		const res = await getBridge().setConnection({ mode: "local" });
		setBusy(false);
		if (!res.ok) setError(res);
		await load();
	};

	const connect = async () => {
		setBusy(true);
		setError(null);
		const res = await getBridge().setConnection({ mode: "remote", url, token: token.trim() || undefined });
		setBusy(false);
		if (!res.ok) {
			setError(res);
			return;
		}
		setToken("");
		await load();
	};

	const onMode = (next: string) => {
		setError(null);
		setMode(next as Mode);
		// Back to this computer at once; a server waits for Connect.
		if (next === "local" && view?.mode === "remote") void switchToLocal();
	};

	return (
		<>
			<SettingsGroup>
				<SettingsRow label="Run chats on" description={locked ? "Set by ORC_REMOTE_URL for this run." : undefined}>
					<Select
						label="Run chats on"
						value={mode}
						disabled={locked || busy}
						options={[
							{ value: "local", label: "This computer" },
							{ value: "remote", label: "A server" },
						]}
						onValueChange={onMode}
					/>
				</SettingsRow>
				<SettingsRow label="Status">
					<span role="status" className="text-right text-control text-settings-muted">
						{connectionSummary(daemon)}
					</span>
				</SettingsRow>
			</SettingsGroup>

			{mode === "remote" ? (
				<SettingsGroup>
					<form
						className="flex flex-col"
						onSubmit={(e) => {
							e.preventDefault();
							void connect();
						}}
					>
						<div className="settings-row-bar flex-col items-stretch gap-1.5">
							<label htmlFor={urlId} className="text-sm leading-5 text-settings-label">
								Address
							</label>
							<Input
								id={urlId}
								value={url}
								disabled={locked || busy}
								onChange={(e) => setUrl(e.target.value)}
								placeholder="http://192.168.1.50:3301"
								spellCheck={false}
								autoComplete="off"
								className="font-mono"
							/>
						</div>
						<div className="settings-row-bar flex-col items-stretch gap-1.5">
							<label htmlFor={tokenId} className="text-sm leading-5 text-settings-label">
								Device token
							</label>
							<Input
								id={tokenId}
								type="password"
								value={token}
								disabled={locked || busy}
								onChange={(e) => setToken(e.target.value)}
								placeholder={savedSameServer ? "Saved; enter a new one to replace it" : "orc_…"}
								spellCheck={false}
								autoComplete="off"
								className="font-mono"
								aria-describedby={`${tokenId}-hint`}
							/>
							<p id={`${tokenId}-hint`} className="text-control leading-4 text-settings-muted">
								Make one on the server with <code className="font-mono">orcd token create {"<name>"}</code>.
							</p>
						</div>
						<div className="settings-row-bar flex-row items-center justify-end gap-2">
							{error ? (
								<p role="alert" className="mr-auto min-w-0 text-control text-error">
									{error.message}
									{error.detail ? <span className="block text-settings-muted">{error.detail}</span> : null}
								</p>
							) : null}
							<Button type="submit" disabled={locked || busy || !url.trim() || (!token.trim() && !savedSameServer)}>
								{busy ? "Connecting…" : view?.mode === "remote" && view.server?.url === url.trim() ? "Reconnect" : "Connect"}
							</Button>
						</div>
					</form>
				</SettingsGroup>
			) : error ? (
				<p role="alert" className="-mt-3 px-(--settings-row-inset) text-control text-error">
					{error.message}
				</p>
			) : null}
		</>
	);
}
