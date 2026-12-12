import { Monitor, Moon, Palette, Sun } from "lucide-react";
import { OptionMenu, OptionMenuContent, OptionMenuItem, OptionMenuLabel, OptionMenuSeparator, OptionMenuTrigger } from "@/components/ui/option-menu";
import { resolveMode, setThemeMode, setThemeStyle, useThemeSettings, type ResolvedMode, type ThemeMode } from "../lib/theme";
import { THEMES, type ThemeDefinition } from "../lib/theme-palettes";

export const MODES: { mode: ThemeMode; label: string; Icon: typeof Sun }[] = [
	{ mode: "system", label: "System", Icon: Monitor },
	{ mode: "light", label: "Light", Icon: Sun },
	{ mode: "dark", label: "Dark", Icon: Moon },
];

/**
 * The theme picker in the sidebar footer: light, dark or the system's mode,
 * then the named color themes. A choice applies to every window at once.
 */
export function AppearanceMenu() {
	const settings = useThemeSettings();
	const resolved = resolveMode(settings.mode);
	return (
		<OptionMenu>
			<OptionMenuTrigger
				showCaret={false}
				aria-label="Appearance"
				title="Appearance"
				className="size-6 shrink-0 justify-center rounded-(--radius-control) px-0 text-muted-foreground hover:text-foreground data-[state=open]:text-foreground"
			>
				<Palette className="size-3.5" aria-hidden="true" />
			</OptionMenuTrigger>
			<OptionMenuContent side="top" align="end" className="min-w-48">
				<OptionMenuLabel>Mode</OptionMenuLabel>
				{MODES.map(({ mode, label, Icon }) => (
					<OptionMenuItem key={mode} radio active={settings.mode === mode} onSelect={() => setThemeMode(mode)} className="text-foreground">
						<Icon className="size-3.5 shrink-0" aria-hidden="true" />
						{label}
					</OptionMenuItem>
				))}
				<OptionMenuSeparator />
				<OptionMenuLabel>Theme</OptionMenuLabel>
				{THEMES.map((theme) => (
					<OptionMenuItem key={theme.id} radio active={settings.style === theme.id} onSelect={() => setThemeStyle(theme.id)} className="text-foreground">
						<ThemeSwatch theme={theme} mode={resolved} />
						{theme.label}
					</OptionMenuItem>
				))}
			</OptionMenuContent>
		</OptionMenu>
	);
}

/** The theme's canvas with its accent and two status hues, in the mode on screen. */
export function ThemeSwatch({ theme, mode }: { theme: ThemeDefinition; mode: ResolvedMode }) {
	const palette = theme[mode];
	return (
		<span
			aria-hidden="true"
			className="flex h-3.5 w-6 shrink-0 items-center justify-center gap-0.5 rounded-xs border border-border"
			style={{ backgroundColor: palette.bg }}
		>
			{[palette.accent, palette.green, palette.orange].map((color, index) => (
				<span key={index} className="size-1 rounded-full" style={{ backgroundColor: color }} />
			))}
		</span>
	);
}
