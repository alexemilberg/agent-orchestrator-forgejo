import { useEffect, useId, useRef, useState } from "react";
import { ChevronLeft, ChevronUp, Folder, FolderGit2, FolderOpen, GitBranch, LoaderCircle } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Pressable } from "@/components/ui/pressable";
import { cn } from "@/lib/utils";
import { Select } from "@/components/ui/select";
import type { CloneProgress, DirListing } from "../../shared/bridge";
import { LOCAL_DAEMON } from "../../shared/daemon-ids";
import type { Daemons } from "../hooks";
import { getBridge } from "../bridge";
import { api } from "../lib/api";
import { cloneStatus, repositoryName, startCloneRun, type CloneRun } from "../lib/clone";

/** Registers a folder on `daemonId`'s machine as a project; resolves with a message when it could not. */
export type RegisterProject = (
	daemonId: string,
	path: string,
	extra?: { name?: string; clonePreparationId?: string },
) => Promise<{ ok: true } | { ok: false; message: string }>;

type Step = { kind: "source" } | { kind: "clone" } | { kind: "folder"; purpose: "add" | "destination" };

/**
 * Add project, one decision at a time (DESIGN.md, Add Project): where the
 * repository comes from, then that source's step. With several daemons up,
 * the first step also picks the daemon the project goes on: its chats run
 * there.
 *
 * - Clone a repository: on the daemon's machine, with git's progress; the
 *   checkout is registered once it is complete, or removed.
 * - Open a folder: this computer's folder picker, or with a server, a
 *   browser over the server's folders.
 */
export function AddProjectDialog({
	open,
	onOpenChange,
	daemons,
	preferredDaemonId,
	register,
}: {
	open: boolean;
	onOpenChange: (open: boolean) => void;
	daemons: Daemons;
	/** The daemon offered first when it is up (the current project's). */
	preferredDaemonId: string | null;
	register: RegisterProject;
}) {
	const ready = (daemons ?? []).filter((d) => d.state.phase === "ready");
	const [chosenId, setChosenId] = useState<string | null>(null);
	const daemon = ready.find((d) => d.id === chosenId) ?? ready.find((d) => d.id === preferredDaemonId) ?? ready[0];
	const daemonId = daemon?.id ?? LOCAL_DAEMON;
	// A server's folders are on its disk: browsed through the daemon, not this computer's picker.
	const remote = daemonId !== LOCAL_DAEMON;
	const daemonHome = daemon?.state.phase === "ready" ? daemon.state.home : null;
	const place = !remote ? "this computer" : (daemons?.length ?? 0) > 1 && daemon ? daemon.label : "the server";
	const [step, setStep] = useState<Step>({ kind: "source" });
	const [url, setUrl] = useState("");
	const [destination, setDestination] = useState("");
	const [progress, setProgress] = useState<CloneProgress | null>(null);
	const [busy, setBusy] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const run = useRef<CloneRun | null>(null);

	// Each opening starts over.
	useEffect(() => {
		if (!open) return;
		setChosenId(null);
		setStep({ kind: "source" });
		setUrl("");
		setDestination("");
		setProgress(null);
		setBusy(false);
		setError(null);
	}, [open]);

	const close = () => {
		run.current?.cancel();
		run.current = null;
		onOpenChange(false);
	};

	const go = (next: Step) => {
		setError(null);
		setStep(next);
	};

	const pickLocalFolder = async (): Promise<string | null> => getBridge().pickFolder();

	const addFolder = async (path: string) => {
		setBusy(true);
		setError(null);
		const res = await register(daemonId, path);
		setBusy(false);
		if (res.ok) onOpenChange(false);
		else setError(res.message);
	};

	const openFolder = async () => {
		if (remote) {
			go({ kind: "folder", purpose: "add" });
			return;
		}
		const path = await pickLocalFolder();
		if (path) await addFolder(path);
	};

	const clone = async () => {
		setError(null);
		if (!repositoryName(url)) {
			setError("Enter a repository URL, such as git@host:owner/repo.git or https://host/owner/repo.");
			return;
		}
		setBusy(true);
		setProgress(null);
		const started = startCloneRun(getBridge(), daemonId, { remoteUrl: url, destinationParent: destination || undefined }, setProgress);
		run.current = started;
		const outcome = await started.done;
		if (run.current !== started) return;
		run.current = null;
		if ("cancelled" in outcome) {
			setBusy(false);
			return;
		}
		if ("error" in outcome) {
			setBusy(false);
			setError(outcome.error.message);
			return;
		}
		const { path, preparationId } = outcome.result;
		const res = await register(daemonId, path, { clonePreparationId: preparationId });
		setBusy(false);
		if (res.ok) {
			onOpenChange(false);
			return;
		}
		// Not a project after all: the checkout goes again.
		await api.cleanupClone(daemonId, path, preparationId);
		setError(res.message);
	};

	const cancelClone = () => {
		run.current?.cancel();
		run.current = null;
		setBusy(false);
		setProgress(null);
	};

	const chooseDestination = async () => {
		if (remote) {
			go({ kind: "folder", purpose: "destination" });
			return;
		}
		const path = await pickLocalFolder();
		if (path) setDestination(path);
	};

	const defaultParent = daemonHome ? joinPath(daemonHome, "repos") : null;

	return (
		<Dialog open={open} onOpenChange={(next) => (next ? onOpenChange(true) : close())}>
			<DialogContent className="max-w-[min(560px,calc(100vw-24px))] gap-0 p-0 outline-none" showCloseButton={step.kind === "source"}>
				{step.kind === "source" ? (
					<SourceStep
						place={place}
						remote={remote}
						daemons={ready.length > 1 ? ready.map((d) => ({ value: d.id, label: d.label })) : null}
						daemonId={daemonId}
						onDaemon={(id) => {
							setError(null);
							setDestination("");
							setChosenId(id);
						}}
						busy={busy}
						error={error}
						onClone={() => go({ kind: "clone" })}
						onOpenFolder={() => void openFolder()}
					/>
				) : step.kind === "clone" ? (
					<CloneStep
						place={place}
						remote={remote}
						url={url}
						destination={destination}
						defaultParent={defaultParent}
						progress={progress}
						busy={busy}
						error={error}
						onUrl={setUrl}
						onDestination={setDestination}
						onChooseDestination={() => void chooseDestination()}
						onBack={() => go({ kind: "source" })}
						onCancel={busy ? cancelClone : close}
						onClone={() => void clone()}
					/>
				) : (
					<FolderStep
						daemonId={daemonId}
						place={place}
						purpose={step.purpose}
						start={step.purpose === "destination" ? destination || defaultParent || undefined : undefined}
						busy={busy}
						error={error}
						onBack={() => go(step.purpose === "destination" ? { kind: "clone" } : { kind: "source" })}
						onCancel={close}
						onChoose={(path) => {
							if (step.purpose === "destination") {
								setDestination(path);
								go({ kind: "clone" });
							} else {
								void addFolder(path);
							}
						}}
					/>
				)}
			</DialogContent>
		</Dialog>
	);
}

function joinPath(parent: string, name: string): string {
	const sep = parent.includes("\\") && !parent.includes("/") ? "\\" : "/";
	return `${parent.replace(/[\\/]+$/, "")}${sep}${name}`;
}

function StepHeader({ title, description, onBack, backDisabled }: { title: string; description: string; onBack?: () => void; backDisabled?: boolean }) {
	return (
		<div className="flex shrink-0 items-center gap-3 px-4 pt-3">
			{onBack ? (
				<Button variant="secondary" size="icon" aria-label="Back" disabled={backDisabled} onClick={onBack}>
					<ChevronLeft aria-hidden />
				</Button>
			) : null}
			<div className="min-w-0 flex-1 pr-8">
				<DialogTitle className="text-subtitle text-balance">{title}</DialogTitle>
				<DialogDescription className="sr-only">{description}</DialogDescription>
			</div>
		</div>
	);
}

function FieldError({ id, message }: { id?: string; message: string | null }) {
	if (!message) return null;
	return (
		<p id={id} role="alert" className="m-0 text-pretty text-label text-destructive">
			{message}
		</p>
	);
}

function SourceStep({
	place,
	remote,
	daemons,
	daemonId,
	onDaemon,
	busy,
	error,
	onClone,
	onOpenFolder,
}: {
	place: string;
	remote: boolean;
	/** The daemons to choose from; null when only one is up. */
	daemons: { value: string; label: string }[] | null;
	daemonId: string;
	onDaemon: (id: string) => void;
	busy: boolean;
	error: string | null;
	onClone: () => void;
	onOpenFolder: () => void;
}) {
	const where = place;
	return (
		<>
			<StepHeader title="Add project" description={`Where the project's repository comes from, on ${where}.`} />
			{daemons ? (
				<div className="flex items-center justify-between gap-3 px-4 pt-4">
					<span className="text-control text-muted-foreground">Chats run on</span>
					<Select label="Chats run on" value={daemonId} options={daemons} disabled={busy} onValueChange={onDaemon} />
				</div>
			) : null}
			<div className="grid grid-cols-1 gap-2 p-4 sm:grid-cols-2">
				<SourceTile Icon={GitBranch} title="Clone a repository" line={`From a Git URL, onto ${where}.`} disabled={busy} onClick={onClone} />
				<SourceTile
					Icon={busy ? LoaderCircle : FolderOpen}
					spin={busy}
					title="Open a folder"
					line={`A repository already on ${remote ? where : "this computer"}.`}
					disabled={busy}
					onClick={onOpenFolder}
				/>
			</div>
			{error ? (
				<div className="px-4 pb-4">
					<FieldError message={error} />
				</div>
			) : null}
		</>
	);
}

function SourceTile({ Icon, title, line, onClick, disabled, spin }: { Icon: typeof Folder; title: string; line: string; onClick: () => void; disabled?: boolean; spin?: boolean }) {
	return (
		<Pressable
			onClick={onClick}
			disabled={disabled}
			className="flex flex-col gap-1 rounded-(--radius-control) bg-interactive-hover px-3 py-3 hover:bg-interactive-active"
		>
			<span className="flex items-center gap-2 text-sm font-medium text-foreground">
				<Icon aria-hidden size={16} className={cn("shrink-0 text-muted-foreground", spin && "animate-spin motion-reduce:animate-none")} />
				{title}
			</span>
			<span className="pl-6 text-label text-muted-foreground">{line}</span>
		</Pressable>
	);
}

function CloneStep({
	place,
	remote,
	url,
	destination,
	defaultParent,
	progress,
	busy,
	error,
	onUrl,
	onDestination,
	onChooseDestination,
	onBack,
	onCancel,
	onClone,
}: {
	place: string;
	remote: boolean;
	url: string;
	destination: string;
	defaultParent: string | null;
	progress: CloneProgress | null;
	busy: boolean;
	error: string | null;
	onUrl: (value: string) => void;
	onDestination: (value: string) => void;
	onChooseDestination: () => void;
	onBack: () => void;
	onCancel: () => void;
	onClone: () => void;
}) {
	const urlId = useId();
	const destId = useId();
	const errorId = useId();
	const name = repositoryName(url);
	const parent = destination.trim() || defaultParent;
	const target = name && parent ? joinPath(parent, name) : null;
	return (
		<form
			className="flex min-h-0 flex-col"
			onSubmit={(e) => {
				e.preventDefault();
				if (!busy) onClone();
			}}
		>
			<StepHeader title="Clone a repository" description={`Clone a Git repository onto ${place} and add it as a project.`} onBack={onBack} backDisabled={busy} />
			<div className="flex flex-col gap-4 px-4 pt-4 pb-1">
				<div className="flex flex-col gap-2">
					<label htmlFor={urlId} className="text-control font-semibold text-foreground">
						Repository URL
					</label>
					<Input
						id={urlId}
						autoFocus
						value={url}
						disabled={busy}
						onChange={(e) => onUrl(e.target.value)}
						placeholder="git@github.com:owner/repo.git"
						spellCheck={false}
						autoCapitalize="none"
						autoComplete="off"
						aria-invalid={error ? true : undefined}
						aria-describedby={error ? errorId : undefined}
						className="font-mono text-control"
					/>
				</div>
				<div className="flex flex-col gap-2">
					<label htmlFor={destId} className="text-control font-semibold text-foreground">
						Destination
					</label>
					<div className="flex h-control-form items-center overflow-hidden rounded-(--radius-control) bg-input/50">
						<div className="relative min-w-0 flex-1">
							<Folder aria-hidden className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground" />
							<Input
								id={destId}
								value={destination}
								disabled={busy}
								onChange={(e) => onDestination(e.target.value)}
								placeholder={defaultParent ?? "The daemon's repos folder"}
								spellCheck={false}
								autoCapitalize="none"
								autoComplete="off"
								className="bg-transparent pl-10 font-mono text-control"
							/>
						</div>
						<Button type="button" variant="ghost" size="none" className="h-full rounded-none border-l border-border/60 px-4" disabled={busy} onClick={onChooseDestination}>
							Choose
						</Button>
					</div>
					<p className="m-0 text-pretty text-label text-muted-foreground">
						{target ? (
							<>
								{busy ? "Cloning into " : "Clones into "}
								<span className="font-mono break-all">{target}</span>
								{remote ? ` on ${place}.` : "."}
							</>
						) : (
							"Private repositories use the Git credentials of the machine the daemon runs on."
						)}
					</p>
				</div>
				<FieldError id={errorId} message={error} />
			</div>
			{busy ? (
				<div role="status" aria-live="polite" className="flex items-center gap-2 px-4 pt-3 text-label text-muted-foreground">
					<LoaderCircle aria-hidden className="size-4 shrink-0 animate-spin motion-reduce:animate-none" />
					<span className="min-w-0 truncate tabular-nums">{cloneStatus(progress)}</span>
				</div>
			) : null}
			<DialogFooter className="flex-row justify-end px-4 pt-4 pb-4">
				<Button type="button" variant="secondary" onClick={onCancel}>
					Cancel
				</Button>
				<Button type="submit" disabled={busy || !url.trim()}>
					{busy ? "Cloning…" : "Clone"}
				</Button>
			</DialogFooter>
		</form>
	);
}

/** A browser over the daemon's folders (`GET /api/v1/fs/dirs`), for a server's disk. */
function FolderStep({
	daemonId,
	place,
	purpose,
	start,
	busy,
	error,
	onBack,
	onCancel,
	onChoose,
}: {
	/** Whose folders: a server's (or this computer's daemon's, for a clone's destination). */
	daemonId: string;
	place: string;
	purpose: "add" | "destination";
	start?: string;
	busy: boolean;
	error: string | null;
	onBack: () => void;
	onCancel: () => void;
	onChoose: (path: string) => void;
}) {
	const [listing, setListing] = useState<DirListing | null>(null);
	const [loading, setLoading] = useState(true);
	const [listError, setListError] = useState<string | null>(null);

	const load = async (path?: string) => {
		setLoading(true);
		setListError(null);
		let res = await api.listDirs(daemonId, path);
		// A destination that does not exist yet starts from the home folder instead.
		if (!res.ok && path && res.error.code === "FS_NOT_FOUND") res = await api.listDirs(daemonId);
		setLoading(false);
		if (res.ok) setListing(res.data);
		else setListError(res.error.message);
	};
	useEffect(() => {
		void load(start);
	}, []);

	const atRoot = listing ? listing.parent === listing.path : true;
	return (
		<div className="flex min-h-0 flex-col">
			<StepHeader
				title={purpose === "add" ? `Open a folder on ${place}` : "Choose where to clone"}
				description="Folders on the machine the daemon runs on."
				onBack={onBack}
				backDisabled={busy}
			/>
			<div className="flex items-center gap-2 px-4 pt-4">
				<Button variant="quiet" size="icon-sm" aria-label="Up one folder" title="Up one folder" disabled={atRoot || loading || busy} onClick={() => listing && void load(listing.parent)}>
					<ChevronUp aria-hidden />
				</Button>
				<span className="min-w-0 flex-1 truncate font-mono text-control text-foreground" title={listing?.path}>
					{listing?.path ?? "…"}
				</span>
			</div>
			<div className="mx-4 mt-2 h-72 overflow-y-auto rounded-(--radius-control) bg-input/50 py-1" aria-busy={loading}>
				{listError ? (
					<p role="alert" className="m-0 px-3 py-2 text-label text-destructive">
						{listError}
					</p>
				) : loading && !listing ? (
					<p className="m-0 flex items-center gap-2 px-3 py-2 text-label text-muted-foreground">
						<LoaderCircle aria-hidden className="size-4 animate-spin motion-reduce:animate-none" />
						Loading folders
					</p>
				) : listing && listing.entries.length === 0 ? (
					<p className="m-0 px-3 py-2 text-label text-muted-foreground">No folders here.</p>
				) : (
					<ul className="m-0 list-none p-0">
						{listing?.entries.map((entry) => (
							<li key={entry.path}>
								<Pressable
									disabled={loading || busy}
									onClick={() => void load(entry.path)}
									className="flex h-8 w-full items-center gap-2 px-3 text-control text-foreground hover:bg-interactive-hover"
								>
									{entry.gitRepo ? <FolderGit2 aria-hidden size={14} className="shrink-0 text-muted-foreground" /> : <Folder aria-hidden size={14} className="shrink-0 text-muted-foreground" />}
									<span className="min-w-0 truncate">{entry.name}</span>
									{entry.gitRepo ? <span className="ml-auto shrink-0 text-label text-muted-foreground">Git repository</span> : null}
								</Pressable>
							</li>
						))}
					</ul>
				)}
				{listing?.truncated ? <p className="m-0 px-3 py-2 text-label text-muted-foreground">Only the first 500 folders are shown.</p> : null}
			</div>
			<div className="px-4 pt-3">
				<FieldError message={error} />
			</div>
			<DialogFooter className="flex-row justify-end px-4 pt-3 pb-4">
				<Button variant="secondary" onClick={onCancel}>
					Cancel
				</Button>
				<Button disabled={!listing || loading || busy} onClick={() => listing && onChoose(listing.path)}>
					{busy ? "Adding…" : purpose === "add" ? "Add this folder" : "Use this folder"}
				</Button>
			</DialogFooter>
		</div>
	);
}
