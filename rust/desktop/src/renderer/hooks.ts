import { useCallback, useEffect, useRef, useState } from "react";
import type { ChangeEvent, DaemonState, ProjectSummary } from "../shared/bridge";
import { api } from "./lib/api";
import { getBridge } from "./bridge";

export function useDaemonState(): DaemonState {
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

/** Calls `listener` for every live change from the daemon. */
export function useDaemonEvents(listener: (event: ChangeEvent) => void): void {
	const ref = useRef(listener);
	ref.current = listener;
	useEffect(() => getBridge().onDaemonEvent((event) => ref.current(event)), []);
}

export interface ProjectsState {
	projects: ProjectSummary[];
	/** True until the first list for the current daemon has loaded. */
	loading: boolean;
	error: string | null;
	/** Bumped each time a list loads, so callers can tell a fresh list from an old one. */
	version: number;
	refresh: () => Promise<void>;
}

/** The project list, reloaded when the daemon (re)starts and on project changes. */
export function useProjects(daemon: DaemonState): ProjectsState {
	const [projects, setProjects] = useState<ProjectSummary[]>([]);
	const [loading, setLoading] = useState(true);
	const [error, setError] = useState<string | null>(null);
	const [version, setVersion] = useState(0);
	const ready = daemon.phase === "ready";
	const daemonKey = daemon.phase === "ready" ? `${daemon.pid}:${daemon.port}` : null;
	// Only the newest request may update state; an older one can finish later.
	const latest = useRef(0);

	const refresh = useCallback(async () => {
		if (!ready) return;
		const request = ++latest.current;
		const res = await api.listProjects();
		if (request !== latest.current) return;
		if (res.ok) {
			setProjects(res.data.projects);
			setVersion((v) => v + 1);
			setError(null);
		} else {
			setError(res.error.message);
		}
		setLoading(false);
	}, [ready]);

	useEffect(() => {
		if (!daemonKey) {
			setLoading(true);
			return;
		}
		void refresh();
	}, [daemonKey, refresh]);

	useDaemonEvents((event) => {
		if (event.type.startsWith("project_")) void refresh();
	});

	return { projects, loading, error, version, refresh };
}
