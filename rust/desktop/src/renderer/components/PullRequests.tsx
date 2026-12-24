import { useEffect, useRef, useState, type FormEvent } from "react";
import { CircleAlert, GitMerge, GitPullRequest, GitPullRequestClosed, GitPullRequestDraft, LoaderCircle, Plus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import type { PullRequest, SessionPullRequests } from "../../shared/bridge";
import { useCoalescedLoader } from "../hooks";
import { api, type ApiResult } from "../lib/api";
import { pullErrorText, pullFacts, pullNames, pullTone, type PullTone } from "../lib/pull-requests";
import { ChangeCounts } from "./ChangeMarks";
import { Empty, Section } from "./RailSection";

/** The hosts are asked at most this often, and again after this long while the rail shows. */
const REFRESH_GAP_MS = 15_000;
const POLL_MS = 60_000;

const TONE: Record<PullTone, string> = {
	bad: "text-error",
	caution: "text-status-in-review",
	running: "text-status-working",
	good: "text-success",
	merged: "text-status-merged",
	neutral: "text-muted-foreground",
};

const GLYPH: Record<PullRequest["state"], typeof GitMerge> = {
	open: GitPullRequest,
	draft: GitPullRequestDraft,
	merged: GitMerge,
	closed: GitPullRequestClosed,
};

/**
 * The chat's pull requests. The daemon attaches those opened from the chat's
 * branch when it is asked to refresh; others are attached here by link or
 * number. What it knew comes first, then what the hosts say now.
 */
export function PullRequests({
	sessionId,
	active,
	refreshKey,
	open,
	onToggle,
}: {
	sessionId: string;
	/** False while the rail is hidden: the hosts are left alone until it shows. */
	active: boolean;
	/** Changes when the agent may have opened or pushed to one. */
	refreshKey: string;
	open: boolean;
	onToggle: () => void;
}) {
	const [data, setData] = useState<SessionPullRequests | null>(null);
	// Kept apart, so that reading what is stored does not clear what the hosts or a detach answered.
	const [storedError, setStoredError] = useState<string | null>(null);
	const [hostsError, setHostsError] = useState<string | null>(null);
	const [detachError, setDetachError] = useState<{ url: string; message: string } | null>(null);
	const [refreshed, setRefreshed] = useState(false);
	const [detaching, setDetaching] = useState<string | null>(null);
	const [attaching, setAttaching] = useState(false);
	// Counts attaches and detaches: a refresh that began before one would bring back the old list.
	const changes = useRef(0);

	const load = async (fromHosts: boolean) => {
		const before = changes.current;
		const res = await api.getPullRequests(sessionId, fromHosts);
		if (changes.current !== before) return;
		if (res.ok) {
			// What is stored says nothing about the hosts: a problem with them stays shown.
			setData((d) => (fromHosts ? res.data : { ...res.data, problem: d?.problem }));
			setStoredError(null);
			if (fromHosts) setHostsError(null);
		} else (fromHosts ? setHostsError : setStoredError)(pullErrorText(res.error));
	};
	// The agent can attach and detach too: what is stored is cheap to read after each of its steps.
	const reload = useCoalescedLoader(() => load(false), 1000);
	const refresh = useCoalescedLoader(async () => {
		await load(true);
		setRefreshed(true);
	}, REFRESH_GAP_MS);
	useEffect(() => {
		if (!active) return;
		reload();
		refresh();
	}, [active, reload, refresh, refreshKey]);
	useEffect(() => {
		if (!active) return;
		const timer = window.setInterval(() => {
			if (document.visibilityState === "visible") refresh();
		}, POLL_MS);
		window.addEventListener("focus", refresh);
		return () => {
			window.clearInterval(timer);
			window.removeEventListener("focus", refresh);
		};
	}, [active, refresh]);

	/** Runs an attach or detach; answers why it failed, if it did. */
	const change = async (call: Promise<ApiResult<SessionPullRequests>>): Promise<string | null> => {
		const res = await call;
		if (!res.ok) return pullErrorText(res.error);
		changes.current++;
		setData((d) => ({ ...res.data, problem: d?.problem }));
		// A refresh this overtook was dropped, but the daemon stored what it found.
		reload();
		return null;
	};
	const detach = async (url: string) => {
		if (detaching) return;
		setDetachError(null);
		setDetaching(url);
		const failed = await change(api.detachPullRequest(sessionId, url));
		if (failed) setDetachError({ url, message: failed });
		setDetaching(null);
	};

	const prs = data?.prs ?? [];
	const names = pullNames(prs);
	const notDetached = prs.some((pr) => pr.url === detachError?.url) ? detachError?.message : undefined;
	const problem = notDetached ?? hostsError ?? storedError ?? data?.problem?.message;
	return (
		<Section
			title="Pull requests"
			meta={prs.length ? String(prs.length) : undefined}
			action={
				data ? (
					<Button
						variant="quiet"
						size="icon-xs"
						aria-label="Attach pull request"
						aria-expanded={open && attaching}
						title="Attach pull request"
						onClick={() => {
							setAttaching(!(open && attaching));
							if (!open) onToggle();
						}}
						className="[&_svg]:size-3.5"
					>
						<Plus />
					</Button>
				) : null
			}
			open={open}
			onToggle={onToggle}
		>
			{attaching ? <AttachForm onAttach={(pr) => change(api.attachPullRequest(sessionId, pr))} onClose={() => setAttaching(false)} /> : null}
			{prs.length > 0 ? (
				<ul className="m-0 flex list-none flex-col p-0">
					{prs.map((pr, i) => (
						<PullRow key={pr.url} pr={pr} name={names[i]} detaching={detaching !== null} onDetach={() => void detach(pr.url)} />
					))}
				</ul>
			) : problem ? null : refreshed ? (
				<Empty>None yet. One opened from this chat's branch shows up here.</Empty>
			) : (
				<p role="status" className="m-0 flex items-center gap-2 px-1.5 text-label text-muted-foreground">
					<LoaderCircle aria-hidden size={14} className="animate-spin motion-reduce:animate-none" />
					Looking for pull requests
				</p>
			)}
			{problem ? (
				<p role="status" className="m-0 flex items-start gap-2 px-1.5 py-1 text-label text-muted-foreground">
					<CircleAlert aria-hidden size={14} className="mt-px shrink-0" />
					<span className="min-w-0 break-words">{problem}</span>
				</p>
			) : null}
		</Section>
	);
}

/** Opens the pull request in the browser; detaching is beside the link, not in it. */
function PullRow({ pr, name, detaching, onDetach }: { pr: PullRequest; name: string; detaching: boolean; onDetach: () => void }) {
	const Glyph = GLYPH[pr.state];
	const checks = pr.ci.checks.filter((c) => c.status === "failed" || c.status === "cancelled").map((c) => `Failed: ${c.name}`);
	return (
		<li className="group/pull relative">
			<a
				href={pr.url}
				target="_blank"
				rel="noreferrer noopener"
				title={[pr.title, `${pr.repo}#${pr.number} by ${pr.author || "a deleted account"}`, `${pr.sourceBranch} → ${pr.targetBranch}`, ...checks].join("\n")}
				className="flex w-full items-start gap-2 rounded-md px-1.5 py-1 text-label text-foreground no-underline outline-none hover:bg-interactive-hover focus-visible:ring-2 focus-visible:ring-ring"
			>
				<Glyph aria-hidden size={14} className={cn("mt-px shrink-0", TONE[pullTone(pr)])} />
				<span className="flex min-w-0 flex-1 flex-col gap-0.5">
					{/* Room for the detach button, which must not move the title. */}
					<span className="truncate pr-6">{pr.title}</span>
					<span className="flex items-start gap-2 text-caption text-muted-foreground">
						<span className="flex min-w-0 flex-1 flex-wrap gap-x-2">
							<span className="font-mono break-all tabular-nums">{name}</span>
							{pullFacts(pr).map((fact) => (
								<span key={fact.label} className={TONE[fact.tone]}>
									{fact.label}
								</span>
							))}
						</span>
						<ChangeCounts additions={pr.additions} deletions={pr.deletions} />
					</span>
				</span>
			</a>
			<Button
				variant="quiet"
				size="icon-xs"
				aria-label={`Detach ${name}`}
				title="Detach from this chat"
				disabled={detaching}
				onClick={onDetach}
				className="absolute top-1 right-1 opacity-0 group-hover/pull:opacity-100 focus-visible:opacity-100 [&_svg]:size-3.5"
			>
				<X />
			</Button>
		</li>
	);
}

function AttachForm({ onAttach, onClose }: { onAttach: (pr: string) => Promise<string | null>; onClose: () => void }) {
	const [value, setValue] = useState("");
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const submit = async (e: FormEvent) => {
		e.preventDefault();
		if (busy || !value.trim()) return;
		setBusy(true);
		const failed = await onAttach(value.trim());
		setBusy(false);
		if (failed) setError(failed);
		else onClose();
	};
	return (
		<form onSubmit={(e) => void submit(e)} className="mb-1 flex flex-col gap-1 px-1.5">
			<div className="flex items-center gap-1.5">
				<Input
					autoFocus
					aria-label="Pull request link or number"
					aria-invalid={error ? true : undefined}
					placeholder="Link or #number"
					value={value}
					onChange={(e) => {
						setValue(e.target.value);
						setError(null);
					}}
					onKeyDown={(e) => {
						if (e.key !== "Escape") return;
						e.stopPropagation();
						onClose();
					}}
					className="h-control-md px-2 text-xs"
				/>
				<Button type="submit" variant="secondary" size="sm" disabled={busy || !value.trim()}>
					{busy ? "Attaching" : "Attach"}
				</Button>
				<Button variant="quiet" size="icon-xs" type="button" aria-label="Cancel" title="Cancel" onClick={onClose}>
					<X className="size-3.5" />
				</Button>
			</div>
			{error ? (
				<p role="alert" className="m-0 text-label break-words text-destructive">
					{error}
				</p>
			) : null}
		</form>
	);
}
