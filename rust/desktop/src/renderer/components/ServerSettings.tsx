import { useEffect, useId, useState } from "react";
import { Pencil, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import type { ConnectionChange, ConnectionsView, DaemonState } from "../../shared/bridge";
import { ENV_DAEMON, LOCAL_DAEMON, MAX_SERVER_NAME } from "../../shared/daemon-ids";
import { getBridge } from "../bridge";
import { useDaemons } from "../hooks";
import { SettingsGroup, SettingsRow } from "./SettingsDialog";

/** One line on a daemon's connection now. */
export function connectionSummary(state: DaemonState): string {
	switch (state.phase) {
		case "starting":
			return state.remote ? "Connecting…" : "Starting…";
		case "ready":
			return `Connected, orc ${state.version}.`;
		case "failed":
			return state.message;
	}
}

type Problem = { message: string; detail?: string };

/**
 * Settings → Servers: which daemons the app runs chats on. This computer's
 * own daemon and any number of `orcd` servers (an address and this
 * computer's device token, from `orcd token create`) can be on at once; each
 * project lives on one of them. A server is saved only once it answers with
 * the token. Turning a daemon off stops its chats.
 */
export function ServerSection() {
	const daemons = useDaemons();
	const [view, setView] = useState<ConnectionsView | null>(null);
	/** The saved server being edited; null while adding a new one. */
	const [editing, setEditing] = useState<string | null>(null);
	const [name, setName] = useState("");
	const [url, setUrl] = useState("");
	const [token, setToken] = useState("");
	/** What is being changed: a daemon's id, or `form` for the form. */
	const [busy, setBusy] = useState<string | null>(null);
	const [error, setError] = useState<Problem | null>(null);
	const [formError, setFormError] = useState<Problem | null>(null);
	const nameId = useId();
	const urlId = useId();
	const tokenId = useId();

	const load = async () => setView(await getBridge().getConnections());
	useEffect(() => {
		void load();
	}, []);

	const locked = view?.fromEnv !== undefined;
	const stateOf = (id: string): DaemonState | undefined => daemons?.find((d) => d.id === id)?.state;
	const edited = editing ? view?.servers.find((s) => s.id === editing) : undefined;
	const keepsToken = edited?.hasToken === true;

	const change = async (key: string, next: ConnectionChange) => {
		setBusy(key);
		setError(null);
		const res = await getBridge().updateConnections(next);
		setBusy(null);
		if (!res.ok) setError(res);
		await load();
	};

	const resetForm = () => {
		setEditing(null);
		setName("");
		setUrl("");
		setToken("");
		setFormError(null);
	};

	const save = async () => {
		setBusy("form");
		setFormError(null);
		const res = await getBridge().updateConnections({ kind: "save-server", id: editing ?? undefined, url, token: token.trim() || undefined, name });
		setBusy(null);
		if (!res.ok) {
			setFormError(res);
			return;
		}
		resetForm();
		await load();
	};

	if (locked) {
		const state = stateOf(ENV_DAEMON);
		return (
			<SettingsGroup>
				<SettingsRow label={view?.fromEnv?.url || "ORC_REMOTE_URL"} description="Set by ORC_REMOTE_URL for this run. Start orc without it to choose servers here.">
					<span role="status" className="text-right text-control text-settings-muted">
						{state ? connectionSummary(state) : "…"}
					</span>
				</SettingsRow>
			</SettingsGroup>
		);
	}

	const localState = stateOf(LOCAL_DAEMON);
	return (
		<>
			<SettingsGroup>
				<SettingsRow
					label="This computer"
					description={view?.local && localState ? connectionSummary(localState) : "Off. Its projects and chats are hidden while it is off."}
				>
					<Switch
						aria-label="Run chats on this computer"
						checked={view?.local ?? false}
						disabled={!view || busy !== null}
						onCheckedChange={(on) => void change(LOCAL_DAEMON, { kind: "local", enabled: on })}
					/>
				</SettingsRow>
			</SettingsGroup>

			{view && view.servers.length > 0 ? (
				<SettingsGroup title="Servers">
					{view.servers.map((server) => {
						const state = server.enabled ? stateOf(server.id) : undefined;
						const label = server.name ?? server.url;
						const status = !server.enabled ? "Off" : state ? connectionSummary(state) : "Connecting…";
						return (
							<SettingsRow
								key={server.id}
								label={label}
								description={
									server.name ? (
										<>
											<span className="font-mono">{server.url}</span> · {status}
										</>
									) : (
										status
									)
								}
							>
								<div className="flex items-center gap-1">
									<Button
										variant="quiet"
										size="icon-xs"
										aria-label={`Edit ${label}`}
										title="Edit"
										disabled={busy !== null}
										onClick={() => {
											setEditing(server.id);
											setName(server.name ?? "");
											setUrl(server.url);
											setToken("");
											setFormError(null);
										}}
									>
										<Pencil />
									</Button>
									<Button
										variant="quiet"
										size="icon-xs"
										aria-label={`Remove ${label}`}
										title="Remove"
										disabled={busy !== null}
										onClick={() => {
											if (editing === server.id) resetForm();
											void change(server.id, { kind: "remove-server", id: server.id });
										}}
										className="hover:text-destructive focus-visible:text-destructive"
									>
										<Trash2 />
									</Button>
									<Switch
										aria-label={`Run chats on ${label}`}
										checked={server.enabled}
										disabled={busy !== null}
										onCheckedChange={(on) => void change(server.id, { kind: "server-enabled", id: server.id, enabled: on })}
										className="ml-1"
									/>
								</div>
							</SettingsRow>
						);
					})}
				</SettingsGroup>
			) : null}

			{error ? (
				<p role="alert" className="-mt-3 px-(--settings-row-inset) text-control text-error">
					{error.message}
					{error.detail ? <span className="block text-settings-muted">{error.detail}</span> : null}
				</p>
			) : null}

			<SettingsGroup title={edited ? "Edit server" : "Add a server"}>
				<form
					className="flex flex-col"
					onSubmit={(e) => {
						e.preventDefault();
						void save();
					}}
				>
					<div className="settings-row-bar flex-col items-stretch gap-1.5">
						<label htmlFor={nameId} className="text-sm leading-5 text-settings-label">
							Name <span className="text-settings-muted">(optional)</span>
						</label>
						<Input
							id={nameId}
							value={name}
							disabled={busy !== null}
							onChange={(e) => setName(e.target.value)}
							placeholder="Home server"
							maxLength={MAX_SERVER_NAME}
							autoComplete="off"
							aria-describedby={`${nameId}-hint`}
						/>
						<p id={`${nameId}-hint`} className="text-control leading-4 text-settings-muted">
							What orc calls this server. Leave it empty to use its address.
						</p>
					</div>
					<div className="settings-row-bar flex-col items-stretch gap-1.5">
						<label htmlFor={urlId} className="text-sm leading-5 text-settings-label">
							Address
						</label>
						<Input
							id={urlId}
							value={url}
							disabled={busy !== null}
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
							disabled={busy !== null}
							onChange={(e) => setToken(e.target.value)}
							placeholder={keepsToken ? "Saved; enter a new one to replace it" : "orc_…"}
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
						{formError ? (
							<p role="alert" className="mr-auto min-w-0 text-control text-error">
								{formError.message}
								{formError.detail ? <span className="block text-settings-muted">{formError.detail}</span> : null}
							</p>
						) : null}
						{edited ? (
							<Button type="button" variant="secondary" disabled={busy !== null} onClick={resetForm}>
								Cancel
							</Button>
						) : null}
						<Button type="submit" disabled={busy !== null || !url.trim() || (!token.trim() && !keepsToken)}>
							{busy === "form" ? (edited ? "Saving…" : "Connecting…") : edited ? "Save" : "Connect"}
						</Button>
					</div>
				</form>
			</SettingsGroup>
		</>
	);
}
