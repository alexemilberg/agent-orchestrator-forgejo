import { useEffect, useState } from "react";
import { CircleAlert, CircleCheck, LoaderCircle } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { ApiErrorBody, DaemonState } from "../../shared/bridge";
import { getBridge } from "../bridge";
import { DetailRow, DetailList } from "./PageLayout";
import { openSettings } from "./SettingsDialog";

/** `GET /api/v1/daemon`. */
interface DaemonDetails {
	service: string;
	version: string;
	pid: number;
	startedAt: string;
	home: string;
	dataDir: string;
}

export function statusLabel(state: DaemonState): string {
	if (state.remote) {
		switch (state.phase) {
			case "starting":
				return "Connecting to server";
			case "ready":
				return "Server connected";
			case "failed":
				return state.reason === "unauthorized" ? "Server refused this computer" : "Server not reachable";
		}
	}
	switch (state.phase) {
		case "starting":
			return "Starting daemon";
		case "ready":
			return "Daemon connected";
		case "failed":
			return "Daemon not running";
	}
}

export function StatusGlyph({ state, size = 14 }: { state: DaemonState; size?: number }) {
	switch (state.phase) {
		case "starting":
			return <LoaderCircle aria-hidden size={size} className="animate-spin text-status-working motion-reduce:animate-none" />;
		case "ready":
			return <CircleCheck aria-hidden size={size} className="text-status-ready" />;
		case "failed":
			return <CircleAlert aria-hidden size={size} className="text-destructive" />;
	}
}

export function DaemonPanel({ state }: { state: DaemonState }) {
	if (state.phase === "starting") {
		return (
			<section aria-live="polite" className="flex items-center gap-2">
				<StatusGlyph state={state} size={18} />
				<h1 className="text-heading-sm font-semibold">{state.remote ? `Connecting to ${state.remote.url}` : "Starting the daemon"}</h1>
			</section>
		);
	}
	if (state.phase === "failed") {
		return <FailedPanel state={state} />;
	}
	return <ReadyPanel state={state} />;
}

function FailedPanel({ state }: { state: Extract<DaemonState, { phase: "failed" }> }) {
	const [restarting, setRestarting] = useState(false);
	const retry = async () => {
		setRestarting(true);
		try {
			await getBridge().restartDaemon();
		} finally {
			setRestarting(false);
		}
	};
	return (
		<section aria-live="polite" className="flex flex-col gap-3">
			<div className="flex items-center gap-2">
				<StatusGlyph state={state} size={18} />
				<h1 className="text-heading-sm font-semibold">{state.message}</h1>
			</div>
			{state.detail ? (
				<pre className="max-h-60 overflow-auto whitespace-pre-wrap rounded-md bg-card p-3 font-mono text-caption text-muted-foreground">
					{state.detail}
				</pre>
			) : null}
			{state.remote && state.reason === "unreachable" ? (
				<p className="text-label text-muted-foreground">orc keeps trying to reconnect.</p>
			) : null}
			<div className="flex gap-2">
				{state.remote && state.reason === "unauthorized" ? (
					<Button onClick={openSettings}>Server settings</Button>
				) : (
					<Button onClick={retry} disabled={restarting}>
						{restarting ? (state.remote ? "Connecting…" : "Starting…") : "Try again"}
					</Button>
				)}
				{state.remote && state.reason !== "unauthorized" ? (
					<Button variant="secondary" onClick={openSettings}>
						Server settings
					</Button>
				) : null}
			</div>
		</section>
	);
}

function ReadyPanel({ state }: { state: Extract<DaemonState, { phase: "ready" }> }) {
	const [details, setDetails] = useState<DaemonDetails | null>(null);
	const [error, setError] = useState<string | null>(null);

	useEffect(() => {
		let live = true;
		setDetails(null);
		setError(null);
		void getBridge()
			.request<DaemonDetails | ApiErrorBody>({ method: "GET", path: "/api/v1/daemon" })
			.then((res) => {
				if (!live) return;
				if (res.ok && res.body && "dataDir" in res.body) {
					setDetails(res.body);
				} else {
					const body = res.body as ApiErrorBody | null;
					setError(body?.message ? `${body.message} (${body.code})` : `The daemon answered ${res.status}.`);
				}
			});
		return () => {
			live = false;
		};
	}, [state.pid, state.port]);

	return (
		<section className="flex flex-col gap-4">
			<div className="flex items-center gap-2">
				<StatusGlyph state={state} size={18} />
				<h1 className="text-heading-sm font-semibold">{state.remote ? "Connected to the server" : "Connected to the daemon"}</h1>
			</div>
			<DetailList>
				<DetailRow label="Version" value={state.version} />
				<DetailRow label="Address" value={state.address} mono />
				{state.remote ? null : <DetailRow label="Process" value={String(state.pid)} mono />}
				<DetailRow label="Data folder" value={details?.dataDir ?? "…"} mono />
			</DetailList>
			{state.versionMismatch ? (
				<p role="alert" className="text-label text-warning">
					The server runs orc {state.versionMismatch.daemon} and this app is {state.versionMismatch.app}. Update the older one; until then some
					things may not work.
				</p>
			) : null}
			{error ? (
				<p role="alert" className="text-label text-destructive">
					{error}
				</p>
			) : null}
		</section>
	);
}
