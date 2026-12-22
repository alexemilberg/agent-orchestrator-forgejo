import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import { Bell, MessageSquare, Palette, Server, SlidersHorizontal, SquareArrowOutUpRight, XIcon, type LucideIcon } from "lucide-react";
import { Dialog as DialogPrimitive } from "radix-ui";
import { DialogOverlay, DialogPortal } from "@/components/ui/dialog";
import { Select } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import { resolveMode, setThemeMode, setThemeStyle, useThemeSettings, type ThemeMode, type ThemeStyle } from "../lib/theme";
import { THEMES } from "../lib/theme-palettes";
import { isSettingsShortcut } from "../lib/shortcuts";
import { chooseOpenInDefault, chooseOpenInTerminal, loadOpenTargets, useOpenTargets } from "../lib/open-targets";
import { preferredTarget } from "../../shared/open-in";
import type { CloseAction, CloseSettings } from "../../shared/window-close";
import { getBridge } from "../bridge";
import { MODES, ThemeSwatch } from "./AppearanceMenu";
import { AppIcon } from "./OpenInButton";
import { NotificationsSection } from "./NotificationSettings";
import { ServerSection } from "./ServerSettings";
import { permissionIcon } from "./ComposerSettings";
import { APPROVAL_MODES, APPROVAL_MODE_LABELS, setChatDefaults, useChatDefaults, type ApprovalMode } from "../lib/chat-defaults";

type SectionId = "general" | "appearance" | "chats" | "notifications" | "server" | "open-in";

const SECTIONS: { id: SectionId; label: string; Icon: LucideIcon }[] = [
	{ id: "general", label: "General", Icon: SlidersHorizontal },
	{ id: "appearance", label: "Appearance", Icon: Palette },
	{ id: "chats", label: "Chats", Icon: MessageSquare },
	{ id: "notifications", label: "Notifications", Icon: Bell },
	{ id: "server", label: "Servers", Icon: Server },
	{ id: "open-in", label: "Open in", Icon: SquareArrowOutUpRight },
];

// Open from anywhere: the sidebar's gear, Ctrl+, (Cmd+,). Held here rather than
// in the sidebar, which unmounts while it is hidden.
let settingsOpen = false;
const openListeners = new Set<() => void>();
function setSettingsOpen(open: boolean) {
	settingsOpen = open;
	openListeners.forEach((l) => l());
}

export function openSettings(): void {
	setSettingsOpen(true);
}

/** Mount once per window: the dialog and its shortcut. */
export function SettingsHost() {
	const open = useSyncExternalStore(
		(listener) => {
			openListeners.add(listener);
			return () => openListeners.delete(listener);
		},
		() => settingsOpen,
	);
	useEffect(() => {
		const onKey = (e: KeyboardEvent) => {
			if (!isSettingsShortcut(e)) return;
			e.preventDefault();
			setSettingsOpen(true);
		};
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, []);
	return <SettingsDialog open={open} onOpenChange={setSettingsOpen} />;
}

/**
 * App settings: one modal, a quiet navigation rail on the left and the
 * section's grouped rows on the right (DESIGN.md, Modal composition). Every
 * choice saves as it is made, so there is no Save button; the ✕ closes it.
 */
export function SettingsDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
	const [section, setSection] = useState<SectionId>("general");
	const current = SECTIONS.find((s) => s.id === section)!;
	return (
		<DialogPrimitive.Root open={open} onOpenChange={onOpenChange}>
			<DialogPortal>
				<DialogOverlay />
				<DialogPrimitive.Content
					className={cn(
						// Sized to its contents, up to 44rem wide and the window's height less a margin.
						"@container/settings fixed top-1/2 left-1/2 z-overlay flex max-h-[calc(100vh-2rem)] min-h-[min(22rem,calc(100vh-2rem))] w-[min(44rem,calc(100vw-2rem))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden",
						"rounded-lg border border-(--color-border-settings-dialog) bg-overlay text-settings-label shadow-(--shadow-popover)",
						"data-[state=open]:animate-modal-in data-[state=closed]:animate-modal-out motion-reduce:animate-none",
					)}
					onOpenAutoFocus={(event) => {
						// Land on the current section, not the close button.
						const target = (event.currentTarget as HTMLElement | null)?.querySelector<HTMLElement>('nav button[aria-current="page"]');
						if (!target) return;
						event.preventDefault();
						target.focus({ preventScroll: true });
					}}
				>
					{/*
					  From 36rem: the rail down the left, the section's title over its rows.
					  Narrower: "Settings" on top, the sections in a row under it, then the rows
					  at full width.
					*/}
					<div
						className={cn(
							"grid min-h-0 flex-1 grid-cols-1 grid-rows-[auto_auto_minmax(0,1fr)] [grid-template-areas:'head'_'nav'_'body']",
							"@xl/settings:grid-cols-[11rem_minmax(0,1fr)] @xl/settings:grid-rows-[auto_minmax(0,1fr)] @xl/settings:[grid-template-areas:'nav_head'_'nav_body']",
						)}
					>
						<header className="flex items-center justify-between gap-2 py-3 pr-3 pl-7 [grid-area:head] @xl/settings:pl-8">
							<DialogPrimitive.Title className="min-w-0 truncate text-base font-semibold text-foreground">
								<span className="@xl/settings:hidden">Settings</span>
								<span className="hidden @xl/settings:inline">{current.label}</span>
							</DialogPrimitive.Title>
							<DialogPrimitive.Description className="sr-only">orc's settings for this computer</DialogPrimitive.Description>
							<DialogPrimitive.Close
								aria-label="Close settings"
								className="flex size-7 shrink-0 items-center justify-center rounded-(--radius-control) text-muted-foreground outline-none hover:bg-interactive-hover hover:text-foreground focus-visible:bg-interactive-hover"
							>
								<XIcon aria-hidden className="size-4" />
							</DialogPrimitive.Close>
						</header>
						<aside className="flex min-w-0 flex-col border-b border-(--color-border-settings-dialog-header) [grid-area:nav] @xl/settings:border-r @xl/settings:border-b-0">
							<p className="hidden px-3 pt-3.5 pb-1 text-micro tracking-wide text-passive @xl/settings:block">Settings</p>
							<nav
								aria-label="Settings sections"
								className="flex gap-1 overflow-x-auto px-4.5 pb-2 [scrollbar-width:none] @xl/settings:flex-col @xl/settings:gap-0.5 @xl/settings:overflow-visible @xl/settings:p-2 @xl/settings:pt-0"
							>
								{SECTIONS.map(({ id, label, Icon }) => (
									<button
										key={id}
										type="button"
										aria-current={id === section ? "page" : undefined}
										onClick={() => setSection(id)}
										className={cn(
											"flex h-8 shrink-0 items-center gap-2 rounded-(--radius-control) px-2.5 text-left text-sm whitespace-nowrap text-muted-foreground outline-none hover:bg-interactive-hover hover:text-foreground focus-visible:bg-interactive-hover focus-visible:text-foreground @xl/settings:w-full",
											id === section && "bg-interactive-hover text-foreground",
										)}
									>
										<Icon aria-hidden className="size-4 shrink-0" />
										<span className="min-w-0 truncate">{label}</span>
									</button>
								))}
							</nav>
						</aside>
						<div className="settings-dialog-body @container/pane flex min-h-0 flex-col gap-6 overflow-y-auto px-3 pt-3 pb-4 [grid-area:body] @xl/settings:px-4 @xl/settings:pt-0">
							{section === "general" ? <GeneralSection /> : section === "appearance" ? <AppearanceSection /> : section === "chats" ? <ChatsSection /> : section === "notifications" ? <NotificationsSection /> : section === "server" ? <ServerSection /> : <OpenInSection />}
						</div>
					</div>
				</DialogPrimitive.Content>
			</DialogPortal>
		</DialogPrimitive.Root>
	);
}

export function SettingsGroup({ title, children }: { title?: string; children: ReactNode }) {
	return (
		<section className="flex flex-col gap-(--size-settings-section-inner-gap)">
			{title ? <h2 className="px-(--settings-row-inset) text-sm font-medium leading-5 text-foreground">{title}</h2> : null}
			<div className="settings-grouped-rows flex flex-col">{children}</div>
		</section>
	);
}

/** A label, an optional muted line under it, the control at the trailing edge. */
export function SettingsRow({ label, description, children }: { label: string; description?: ReactNode; children: ReactNode }) {
	return (
		// Under 24rem of pane the control drops under its label rather than squeezing it.
		<div className="settings-row-bar flex-col items-stretch gap-2 @sm/pane:flex-row @sm/pane:items-center @sm/pane:gap-(--size-settings-row-icon-gap)">
			<div className="min-w-0 flex-1">
				<div className="text-sm leading-5 text-settings-label">{label}</div>
				{description ? <div className="mt-0.5 text-pretty text-control leading-4 text-settings-muted">{description}</div> : null}
			</div>
			<div className="flex max-w-full min-w-0 shrink-0 items-center @sm/pane:max-w-[60%] @sm/pane:justify-end">{children}</div>
		</div>
	);
}

const CLOSE_OPTIONS: { value: CloseAction; label: string; description: string }[] = [
	{ value: "tray", label: "Keep running in the tray", description: "Chats and schedules carry on. Open or quit orc from its tray icon." },
	{ value: "quit", label: "Quit orc", description: "Chats running on this computer stop, and schedules wait until orc is open again." },
	{ value: "ask", label: "Ask every time", description: "Choose each time you close the window." },
];

function GeneralSection() {
	const [settings, setSettings] = useState<CloseSettings | null>(null);
	const [error, setError] = useState<string | null>(null);
	useEffect(() => {
		let live = true;
		const load = () =>
			void getBridge()
				.getCloseSettings()
				.then((next) => live && setSettings(next), () => {});
		load();
		// The close dialog's "Remember my choice" changes it from outside this page.
		window.addEventListener("focus", load);
		return () => {
			live = false;
			window.removeEventListener("focus", load);
		};
	}, []);
	const choose = async (action: CloseAction) => {
		const saved = await getBridge().setCloseAction(action).catch(() => false);
		setError(saved ? null : "The choice could not be saved, so it lasts only until orc quits.");
		setSettings((current) => current && { ...current, action });
	};
	const noTray = settings !== null && !settings.trayAvailable;
	return (
		<>
			<SettingsGroup>
				<SettingsRow
					label="When I close the window"
					description={noTray ? "orc has no tray icon here, so closing the last window quits it." : CLOSE_OPTIONS.find((o) => o.value === settings?.action)?.description}
				>
					<Select
						label="When I close the window"
						value={noTray ? "quit" : (settings?.action ?? null)}
						placeholder="Loading…"
						disabled={settings === null || noTray}
						options={CLOSE_OPTIONS}
						onValueChange={(action) => void choose(action as CloseAction)}
					/>
				</SettingsRow>
			</SettingsGroup>
			{error ? (
				<p role="alert" className="-mt-3 px-(--settings-row-inset) text-control text-error">
					{error}
				</p>
			) : null}
		</>
	);
}

function AppearanceSection() {
	const settings = useThemeSettings();
	const resolved = resolveMode(settings.mode);
	return (
		<SettingsGroup>
			<SettingsRow label="Mode">
				<Select
					label="Mode"
					value={settings.mode}
					options={MODES.map(({ mode, label, Icon }) => ({ value: mode, label, icon: <Icon aria-hidden className="size-3.5 shrink-0" /> }))}
					onValueChange={(mode) => setThemeMode(mode as ThemeMode)}
				/>
			</SettingsRow>
			<SettingsRow label="Theme">
				<Select
					label="Theme"
					value={settings.style}
					options={THEMES.map((theme) => ({ value: theme.id, label: theme.label, icon: <ThemeSwatch theme={theme} mode={resolved} /> }))}
					onValueChange={(style) => setThemeStyle(style as ThemeStyle)}
				/>
			</SettingsRow>
		</SettingsGroup>
	);
}

function ChatsSection() {
	const defaults = useChatDefaults();
	return (
		<SettingsGroup title="Default conversation mode">
			<SettingsRow
				label="Permissions"
				description={
					defaults.approvalMode === "bypass-permissions" ? (
						<span className="text-warning">Every new chat edits files and runs commands without asking first.</span>
					) : (
						"What a new chat starts with. Where its agent doesn't offer it, the chat starts by asking for approval."
					)
				}
			>
				<Select
					label="Permissions"
					value={defaults.approvalMode}
					options={APPROVAL_MODES.map((value) => {
						const Icon = permissionIcon(value);
						return { value, label: APPROVAL_MODE_LABELS[value], icon: <Icon aria-hidden className={cn("size-3.5 shrink-0", value === "bypass-permissions" && "text-warning")} /> };
					})}
					onValueChange={(approvalMode) => setChatDefaults({ approvalMode: approvalMode as ApprovalMode })}
				/>
			</SettingsRow>
			<SettingsRow label="Start in plan mode" description="The agent plans before it changes anything. Where its agent has no plan mode, the chat starts without it.">
				<Switch aria-label="Start new chats in plan mode" checked={defaults.planMode} onCheckedChange={(planMode) => setChatDefaults({ planMode })} />
			</SettingsRow>
		</SettingsGroup>
	);
}

function OpenInSection() {
	const state = useOpenTargets();
	const [error, setError] = useState<string | null>(null);
	const targets = state?.targets ?? [];
	const terminalEditors = targets.filter((t) => t.inTerminal);
	const hosts = targets.filter((t) => t.runsEditors);
	const save = async (choice: Promise<string | null>) => setError(await choice);
	const refresh = () => void loadOpenTargets();

	return (
		<>
			<SettingsGroup>
				<SettingsRow label="Default app" description="What the Open in button at the top of a chat opens the worktree in.">
					<Select
						label="Default app"
						value={preferredTarget(state)?.id ?? null}
						placeholder={state ? "None found" : "Looking for apps…"}
						options={targets.map((t) => ({ value: t.id, label: t.name, icon: <AppIcon target={t} /> }))}
						onValueChange={(id) => void save(chooseOpenInDefault(id))}
						onOpenIntent={refresh}
					/>
				</SettingsRow>
				<SettingsRow
					label="Terminal for terminal editors"
					description={
						terminalEditors.length > 0
							? `${listNames(terminalEditors.map((t) => t.name))} ${terminalEditors.length === 1 ? "opens" : "open"} in this terminal.`
							: "Neovim, Vim and Helix open in this terminal once one is installed."
					}
				>
					<Select
						label="Terminal"
						value={state?.terminalId ?? null}
						placeholder={state ? "None found" : "Looking for terminals…"}
						options={hosts.map((t) => ({ value: t.id, label: t.name, icon: <AppIcon target={t} /> }))}
						onValueChange={(id) => void save(chooseOpenInTerminal(id))}
						onOpenIntent={refresh}
					/>
				</SettingsRow>
			</SettingsGroup>
			{error ? (
				<p role="alert" className="-mt-3 px-(--settings-row-inset) text-control text-error">
					{error}
				</p>
			) : null}
		</>
	);
}

function listNames(names: string[]): string {
	if (names.length <= 1) return names.join("");
	return `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}
