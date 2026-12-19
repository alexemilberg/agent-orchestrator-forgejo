import { Fragment, useState } from "react";
import { CodeXml, Folder, SquareTerminal } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
	OptionMenu,
	OptionMenuContent,
	OptionMenuItem,
	OptionMenuLabel,
	OptionMenuSeparator,
	OptionMenuSub,
	OptionMenuSubContent,
	OptionMenuSubTrigger,
	OptionMenuTrigger,
} from "@/components/ui/option-menu";
import { cn } from "@/lib/utils";
import type { SessionView } from "../../shared/bridge";
import { preferredTarget, type OpenTarget } from "../../shared/open-in";
import { getBridge } from "../bridge";
import { openInGroups, worktreeUnavailable } from "../lib/open-in";
import { chooseOpenInTerminal, getOpenTargets, loadOpenTargets, setOpenTargets, useOpenTargets } from "../lib/open-targets";
import { isRemote } from "../hooks";

/**
 * Opens the chat's worktree in an installed editor, the file manager or a
 * terminal: the app's logo opens it in the one used last, the chevron lists
 * them all. Sits at the right of the chat's tab bar.
 */
export function OpenInButton(props: { session: SessionView; onError: (message: string | null) => void }) {
	// A server's chat: the worktree is on its disk, not this computer's.
	return isRemote(props.session.id) ? null : <LocalOpenInButton {...props} />;
}

function LocalOpenInButton({ session, onError }: { session: SessionView; onError: (message: string | null) => void }) {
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
			else {
				const current = getOpenTargets();
				if (current) setOpenTargets({ ...current, preferredId: res.target.id });
			}
		} catch (error) {
			onError(error instanceof Error ? error.message : `Could not open ${target.name}.`);
		} finally {
			setOpening(false);
		}
	};

	const chooseTerminal = async (terminal: OpenTarget) => {
		onError(null);
		const error = await chooseOpenInTerminal(terminal.id);
		if (error) onError(error);
	};

	const hosts = state?.targets.filter((t) => t.runsEditors) ?? [];
	const host = hosts.find((t) => t.id === state?.terminalId);
	const showTerminalChoice = hosts.length > 0 && state?.targets.some((t) => t.inTerminal) === true;
	const appName = (target: OpenTarget) => (target.inTerminal && host ? `${target.name} in ${host.name}` : target.name);
	const mainLabel = unavailable ?? (main ? `Open worktree in ${appName(main)}` : "Looking for editors");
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
					onPointerEnter={() => void loadOpenTargets()}
					onFocus={() => void loadOpenTargets()}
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
					{showTerminalChoice ? (
						<>
							<OptionMenuSeparator />
							<OptionMenuSub>
								<OptionMenuSubTrigger className="text-foreground">
									<SquareTerminal aria-hidden className="size-4 shrink-0" />
									<span className="min-w-0 truncate">Run terminal editors in</span>
									{host ? <span className="ml-3 truncate text-muted-foreground">{host.name}</span> : null}
								</OptionMenuSubTrigger>
								<OptionMenuSubContent className="min-w-44">
									{hosts.map((terminal) => (
										<OptionMenuItem
											key={terminal.id}
											radio
											active={terminal.id === host?.id}
											onSelect={() => void chooseTerminal(terminal)}
											className="text-foreground"
										>
											<AppIcon target={terminal} />
											<span className="min-w-0 truncate">{terminal.name}</span>
										</OptionMenuItem>
									))}
								</OptionMenuSubContent>
							</OptionMenuSub>
						</>
					) : null}
				</OptionMenuContent>
			</OptionMenu>
		</div>
	);
}

/** The app's own logo, or a plain glyph for its kind when none could be read. */
export function AppIcon({ target, className }: { target: OpenTarget | undefined; className?: string }) {
	if (target?.iconDataUrl) return <img src={target.iconDataUrl} alt="" aria-hidden draggable={false} className={cn("size-4 shrink-0", className)} />;
	const Glyph = target?.kind === "file_manager" ? Folder : target?.kind === "terminal" || target?.inTerminal ? SquareTerminal : CodeXml;
	return <Glyph aria-hidden className={cn("size-4 shrink-0", className)} />;
}
