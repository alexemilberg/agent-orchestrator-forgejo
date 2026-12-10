import { Fragment, useEffect, useState, useSyncExternalStore } from "react";
import { CodeXml, Folder, SquareTerminal } from "lucide-react";
import { Button } from "@/components/ui/button";
import { OptionMenu, OptionMenuContent, OptionMenuItem, OptionMenuLabel, OptionMenuSeparator, OptionMenuTrigger } from "@/components/ui/option-menu";
import { cn } from "@/lib/utils";
import type { SessionView } from "../../shared/bridge";
import { preferredTarget, type OpenTarget, type OpenTargets } from "../../shared/open-in";
import { getBridge } from "../bridge";
import { openInGroups, worktreeUnavailable } from "../lib/open-in";

// The installed apps, shared by every chat: the main process scans for them
// once and keeps the result briefly, so asking again is cheap.
let targets: OpenTargets | null = null;
let loading: Promise<void> | null = null;
const listeners = new Set<() => void>();

function setTargets(next: OpenTargets) {
	targets = next;
	listeners.forEach((l) => l());
}

function loadTargets(): Promise<void> {
	loading ??= getBridge()
		.getOpenTargets()
		.then(setTargets, () => {})
		.finally(() => {
			loading = null;
		});
	return loading;
}

function useOpenTargets(): OpenTargets | null {
	const state = useSyncExternalStore(
		(listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		() => targets,
	);
	useEffect(() => {
		if (!targets) void loadTargets();
	}, []);
	return state;
}

/**
 * Opens the chat's worktree in an installed editor, the file manager or a
 * terminal: the app's logo opens it in the one used last, the chevron lists
 * them all. Sits at the right of the chat's tab bar.
 */
export function OpenInButton({ session, onError }: { session: SessionView; onError: (message: string | null) => void }) {
	const state = useOpenTargets();
	const [opening, setOpening] = useState(false);
	const main = preferredTarget(state);
	const unavailable = worktreeUnavailable(session);
	const disabled = unavailable !== null || !main || opening;

	const open = async (target: OpenTarget) => {
		setOpening(true);
		onError(null);
		try {
			const res = await getBridge().openSessionIn(session.id, target.id);
			if (!res.ok) onError(res.message);
			else if (targets) setTargets({ ...targets, preferredId: res.target.id });
		} catch (error) {
			onError(error instanceof Error ? error.message : `Could not open ${target.name}.`);
		} finally {
			setOpening(false);
		}
	};

	const mainLabel = unavailable ?? (main ? `Open worktree in ${main.name}` : "Looking for editors");
	return (
		<div className="flex items-center" role="group" aria-label="Open worktree">
			<Button variant="quiet" size="icon-sm" aria-label={mainLabel} title={mainLabel} disabled={disabled} onClick={() => main && void open(main)}>
				<AppIcon target={main} />
			</Button>
			<OptionMenu>
				<OptionMenuTrigger
					aria-label="Open worktree in…"
					title={unavailable ?? "Open worktree in…"}
					disabled={unavailable !== null || opening}
					// Ask again on approach, so an app installed since shows when it opens.
					onPointerEnter={() => void loadTargets()}
					onFocus={() => void loadTargets()}
					className="h-control-md w-4 justify-center rounded-(--radius-control) text-muted-foreground hover:text-foreground data-[state=open]:text-foreground"
				/>
				<OptionMenuContent align="end" className="min-w-52">
					<OptionMenuLabel>Open worktree in</OptionMenuLabel>
					{state === null ? (
						<p className="m-0 px-2 py-1.5 text-control text-muted-foreground">Looking for apps…</p>
					) : (
						openInGroups(state.targets).map((group, index) => (
							<Fragment key={group[0]!.kind}>
								{index > 0 ? <OptionMenuSeparator /> : null}
								{group.map((target) => (
									<OptionMenuItem key={target.id} radio active={target.id === main?.id} onSelect={() => void open(target)} className="text-foreground">
										<AppIcon target={target} />
										<span className="min-w-0 truncate">{target.name}</span>
									</OptionMenuItem>
								))}
							</Fragment>
						))
					)}
				</OptionMenuContent>
			</OptionMenu>
		</div>
	);
}

/** The app's own logo, or a plain glyph for its kind when none could be read. */
function AppIcon({ target, className }: { target: OpenTarget | undefined; className?: string }) {
	if (target?.iconDataUrl) return <img src={target.iconDataUrl} alt="" aria-hidden draggable={false} className={cn("size-4 shrink-0", className)} />;
	const Glyph = target?.kind === "file_manager" ? Folder : target?.kind === "terminal" ? SquareTerminal : CodeXml;
	return <Glyph aria-hidden className={cn("size-4 shrink-0", className)} />;
}
