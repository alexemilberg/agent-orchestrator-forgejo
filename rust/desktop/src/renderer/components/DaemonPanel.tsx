import { useEffect, useState } from "react";
import { CircleAlert, CircleCheck, LoaderCircle } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { DaemonInfo, DaemonState } from "../../shared/bridge";
import { getBridge } from "../bridge";
import type { Daemons } from "../hooks";
import { api, type DaemonDetails } from "../lib/api";
import { DetailRow, DetailList } from "./PageLayout";
import { openSettings } from "./SettingsDialog";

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

/**
 * The state that stands for several daemons in one glyph: the worst of
 * them (failed, then starting), or ready when all are.
 */
export function overallState(daemons: Daemons): DaemonState {
	if (!daemons) return { phase: "starting" };
	const failed = daemons.find((d) => d.state.phase === "failed");
	if (failed) return failed.state;
	const starting = daemons.find((d) => d.state.phase === "starting");
	if (starting) return starting.state;
	return daemons[0]?.state ?? { phase: "failed", message: "Not connected to a daemon" };
}

/** One line on every daemon, for the sidebar's footer. */
export function daemonsLabel(daemons: Daemons): string {
	if (!daemons) return "Starting";
	if (daemons.length === 0) return "No daemon";
	if (daemons.length === 1) return statusLabel(daemons[0].state);
	const ready = daemons.filter((d) => d.state.phase === "ready").length;
	const failed = daemons.filter((d) => d.state.phase === "failed").length;
	if (ready === daemons.length) return `${daemons.length} daemons connected`;
	if (failed > 0) return `${failed} of ${daemons.length} daemons not connected`;
	return `Connecting to ${daemons.length - ready} of ${daemons.length} daemons`;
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

/** Every daemon's panel, one under another; a note when the app is connected to none. */
export function DaemonPanels({ daemons }: { daemons: Daemons }) {
	if (daemons === null) return <DaemonPanel daemon={{ id: "", label: "", state: { phase: "starting" } }} />;
	if (daemons.length === 0) {
		return (
			<section className="flex flex-col items-start gap-3">
				<h1 className="m-0 text-heading-sm font-semibold">Not connected to a daemon</h1>
				<p className="m-0 text-body text-muted-foreground">Turn on this computer's daemon or connect to a server to run chats.</p>
				<Button onClick={openSettings}>Server settings</Button>
			</section>
		);
	}
	const named = daemons.length > 1;
	return (
		<div className="flex flex-col gap-8">
			{daemons.map((daemon) => (
				<DaemonPanel key={daemon.id} daemon={daemon} named={named} />
			))}
		</div>
	);
}

/**
 * One daemon's state. `named`: the app has several, so the heading names
 * this one (This computer, or the server's address).
 */
export function DaemonPanel({ daemon, named = false }: { daemon: DaemonInfo; named?: boolean }) {
	const { state } = daemon;
	if (state.phase === "starting") {
		return (
			<section aria-live="polite" className="flex items-center gap-2">
				<StatusGlyph state={state} size={18} />
				<h1 className="text-heading-sm font-semibold">
					{named ? `${daemon.label}: ${statusLabel(state).toLowerCase()}` : state.remote ? `Connecting to ${state.remote.url}` : "Starting the daemon"}
				</h1>
			</section>
		);
	}
	if (state.phase === "failed") {
		return <FailedPanel daemon={daemon} state={state} named={named} />;
	}
	return <ReadyPanel daemon={daemon} state={state} named={named} />;
}

function FailedPanel({ daemon, state, named }: { daemon: DaemonInfo; state: Extract<DaemonState, { phase: "failed" }>; named: boolean }) {
	const [restarting, setRestarting] = useState(false);
	const retry = async () => {
		setRestarting(true);
		try {
			await getBridge().restartDaemon(daemon.id);
		} finally {
			setRestarting(false);
		}
	};
	return (
		<section aria-live="polite" className="flex flex-col gap-3">
			<div className="flex items-center gap-2">
				<StatusGlyph state={state} size={18} />
				<h1 className="text-heading-sm font-semibold">{named ? `${daemon.label}: ${state.message}` : state.message}</h1>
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

function ReadyPanel({ daemon, state, named }: { daemon: DaemonInfo; state: Extract<DaemonState, { phase: "ready" }>; named: boolean }) {
	const [details, setDetails] = useState<DaemonDetails | null>(null);
	const [error, setError] = useState<string | null>(null);

	useEffect(() => {
		let live = true;
		setDetails(null);
		setError(null);
		void api.getDaemonDetails(daemon.id).then((res) => {
			if (!live) return;
			if (res.ok && typeof res.data.dataDir === "string") setDetails(res.data);
			else if (res.ok) setError("The daemon did not say where its data is.");
			else setError(`${res.error.message} (${res.error.code})`);
		});
		return () => {
			live = false;
		};
	}, [daemon.id, state.pid, state.port]);

	return (
		<section className="flex flex-col gap-4">
			<div className="flex items-center gap-2">
				<StatusGlyph state={state} size={18} />
				<h1 className="text-heading-sm font-semibold">{named ? daemon.label : state.remote ? "Connected to the server" : "Connected to the daemon"}</h1>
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
