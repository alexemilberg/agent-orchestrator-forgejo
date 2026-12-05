import { useEffect, useState } from "react";
import { CircleAlert, CircleCheck, LoaderCircle } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { ApiErrorBody, DaemonState } from "../shared/bridge";
import { getBridge } from "./bridge";

/** `GET /api/v1/daemon`. */
interface DaemonDetails {
	service: string;
	version: string;
	pid: number;
	startedAt: string;
	home: string;
	dataDir: string;
}

function useDaemonState(): DaemonState {
	const [state, setState] = useState<DaemonState>({ phase: "starting" });
	useEffect(() => {
		const bridge = getBridge();
		let live = true;
		const unsubscribe = bridge.onDaemonState((next) => {
			if (live) setState(next);
		});
		void bridge.getDaemonState().then((initial) => {
			if (live) setState(initial);
		});
		return () => {
			live = false;
			unsubscribe();
		};
	}, []);
	return state;
}

export function App() {
	const state = useDaemonState();
	return (
		<div className="flex h-full">
			<Sidebar state={state} />
			<main className="flex min-w-0 flex-1 flex-col">
				<header className="flex h-9 shrink-0 items-center border-b border-border px-4 text-control font-medium">Home</header>
				<div className="flex flex-1 justify-center overflow-auto px-6 py-10">
					<div className="w-full max-w-[640px]">
						<DaemonPanel state={state} />
					</div>
				</div>
			</main>
		</div>
	);
}

function Sidebar({ state }: { state: DaemonState }) {
	return (
		<aside className="flex w-[240px] shrink-0 flex-col border-r border-border bg-sidebar text-sidebar-foreground">
			<div data-sidebar-brand className="flex h-9 items-center gap-1.5 px-3 text-control">
				<span className="font-semibold">Orchestrator</span>
				<span className="text-passive">Rust preview</span>
			</div>
			<div className="flex-1" />
			<div className="flex h-9 items-center gap-2 border-t border-border px-3 text-caption text-muted-foreground">
				<StatusGlyph state={state} />
				<span>{statusLabel(state)}</span>
			</div>
		</aside>
	);
}

function statusLabel(state: DaemonState): string {
	switch (state.phase) {
		case "starting":
			return "Starting daemon";
		case "ready":
			return "Daemon connected";
		case "failed":
			return "Daemon not running";
	}
}

function StatusGlyph({ state, size = 14 }: { state: DaemonState; size?: number }) {
	switch (state.phase) {
		case "starting":
			return <LoaderCircle aria-hidden size={size} className="animate-spin text-status-working motion-reduce:animate-none" />;
		case "ready":
			return <CircleCheck aria-hidden size={size} className="text-status-ready" />;
		case "failed":
			return <CircleAlert aria-hidden size={size} className="text-destructive" />;
	}
}

function DaemonPanel({ state }: { state: DaemonState }) {
	if (state.phase === "starting") {
		return (
			<section aria-live="polite" className="flex items-center gap-2">
				<StatusGlyph state={state} size={18} />
				<h1 className="text-heading-sm font-semibold">Starting the daemon</h1>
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
			<div>
				<Button onClick={retry} disabled={restarting}>
					{restarting ? "Starting…" : "Try again"}
				</Button>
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
				<h1 className="text-heading-sm font-semibold">Connected to the daemon</h1>
			</div>
			<dl className="grid grid-cols-[max-content_1fr] gap-x-6 gap-y-2 text-body">
				<Row label="Version" value={state.version} />
				<Row label="Address" value={`127.0.0.1:${state.port}`} mono />
				<Row label="Process" value={String(state.pid)} mono />
				<Row label="Data folder" value={details?.dataDir ?? "…"} mono />
			</dl>
			{error ? (
				<p role="alert" className="text-label text-destructive">
					{error}
				</p>
			) : null}
		</section>
	);
}

function Row({ label, value, mono = false }: { label: string; value: string; mono?: boolean }) {
	return (
		<>
			<dt className="text-muted-foreground">{label}</dt>
			<dd className={mono ? "m-0 break-all font-mono text-label tabular-nums" : "m-0"}>{value}</dd>
		</>
	);
}
