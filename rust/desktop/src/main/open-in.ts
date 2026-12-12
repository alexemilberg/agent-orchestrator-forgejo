// "Open in": finds the editors, file manager and terminals installed on this
// machine and opens a chat's worktree in one. Detection follows the old app's
// editor handoff (legacy/agent-orchestrator, frontend/src/main/editor-handoff.ts):
// PATH first, then each platform's usual install folders.
import { closeSync, constants, lstatSync, openSync, readdirSync, readSync, statSync } from "node:fs";
import path from "node:path";
import type { OpenTarget, OpenTargets } from "../shared/open-in";
import { spawnSpec } from "./launch-command";

type Platform = NodeJS.Platform;

/** Windows install roots, filled in from the environment when probed. */
const LOCAL_PROGRAMS = "%LOCALAPPDATA%\\Programs";
const PROGRAM_FILES = "%ProgramFiles%";
const PROGRAM_FILES_X86 = "%ProgramFiles(x86)%";

interface EditorCandidate {
	id: string;
	name: string;
	/** CLI names looked up on PATH, in order. */
	commands: string[];
	/** macOS app bundles (without `.app`) in /Applications or ~/Applications. */
	macApps?: string[];
	/**
	 * Windows install folders, probed after PATH: a root, then folder names. A
	 * name ending in `*` matches by prefix (versioned folders), newest first.
	 */
	winDirs?: string[][];
	/**
	 * Windows: the app's own executable, looked for beside the CLI and up to
	 * three folders above it. It is launched instead of a `.cmd` shim (no
	 * console window, no cmd.exe parsing of the path) and gives the icon.
	 */
	winExe?: string[];
	/** Only on these platforms. */
	platforms?: Platform[];
}

function jetbrains(id: string, name: string, command: string, folder: string, macApps: string[] = [name]): EditorCandidate {
	return {
		id,
		name,
		commands: [`${command}64`, command],
		macApps,
		winDirs: [
			[PROGRAM_FILES, "JetBrains", `${folder}*`, "bin"],
			[LOCAL_PROGRAMS, `${folder}*`, "bin"],
		],
		winExe: [`${command}64.exe`],
	};
}

function electronEditor(id: string, name: string, command: string, folder: string, exe: string, macApp: string): EditorCandidate {
	return {
		id,
		name,
		commands: [command],
		macApps: [macApp],
		winDirs: [
			[LOCAL_PROGRAMS, folder, "bin"],
			[LOCAL_PROGRAMS, folder, "resources", "app", "bin"],
			[PROGRAM_FILES, folder, "bin"],
		],
		winExe: [exe],
	};
}

/** In menu order. */
export const EDITORS: EditorCandidate[] = [
	electronEditor("vscode", "VS Code", "code", "Microsoft VS Code", "Code.exe", "Visual Studio Code"),
	electronEditor("cursor", "Cursor", "cursor", "cursor", "Cursor.exe", "Cursor"),
	electronEditor("windsurf", "Windsurf", "windsurf", "Windsurf", "Windsurf.exe", "Windsurf"),
	{ id: "zed", name: "Zed", commands: ["zed"], macApps: ["Zed"], winDirs: [[LOCAL_PROGRAMS, "Zed", "bin"]], winExe: ["Zed.exe"] },
	electronEditor("vscode-insiders", "VS Code Insiders", "code-insiders", "Microsoft VS Code Insiders", "Code - Insiders.exe", "Visual Studio Code - Insiders"),
	electronEditor("vscodium", "VSCodium", "codium", "VSCodium", "VSCodium.exe", "VSCodium"),
	electronEditor("trae", "Trae", "trae", "Trae", "Trae.exe", "Trae"),
	electronEditor("kiro", "Kiro", "kiro", "Kiro", "Kiro.exe", "Kiro"),
	electronEditor("positron", "Positron", "positron", "Positron", "Positron.exe", "Positron"),
	electronEditor("antigravity", "Antigravity", "antigravity", "Antigravity", "Antigravity.exe", "Antigravity"),
	{
		id: "sublime",
		name: "Sublime Text",
		commands: ["subl"],
		macApps: ["Sublime Text"],
		winDirs: [[PROGRAM_FILES, "Sublime Text"], [PROGRAM_FILES, "Sublime Text 3"], [LOCAL_PROGRAMS, "Sublime Text"]],
		winExe: ["sublime_text.exe"],
	},
	jetbrains("intellij", "IntelliJ IDEA", "idea", "IntelliJ IDEA", ["IntelliJ IDEA", "IntelliJ IDEA Ultimate", "IntelliJ IDEA CE"]),
	jetbrains("webstorm", "WebStorm", "webstorm", "WebStorm"),
	jetbrains("pycharm", "PyCharm", "pycharm", "PyCharm", ["PyCharm", "PyCharm Professional Edition", "PyCharm CE"]),
	jetbrains("goland", "GoLand", "goland", "GoLand"),
	jetbrains("rustrover", "RustRover", "rustrover", "RustRover"),
	jetbrains("clion", "CLion", "clion", "CLion"),
	jetbrains("rider", "Rider", "rider", "JetBrains Rider", ["Rider"]),
	jetbrains("phpstorm", "PhpStorm", "phpstorm", "PhpStorm"),
	jetbrains("rubymine", "RubyMine", "rubymine", "RubyMine"),
	{
		id: "android-studio",
		name: "Android Studio",
		commands: ["studio64", "studio"],
		macApps: ["Android Studio"],
		winDirs: [[PROGRAM_FILES, "Android", "Android Studio", "bin"]],
		winExe: ["studio64.exe"],
	},
	{
		id: "visual-studio",
		name: "Visual Studio",
		commands: ["devenv"],
		platforms: ["win32"],
		winDirs: [
			[PROGRAM_FILES, "Microsoft Visual Studio", "*", "*", "Common7", "IDE"],
			[PROGRAM_FILES_X86, "Microsoft Visual Studio", "*", "*", "Common7", "IDE"],
		],
		winExe: ["devenv.exe"],
	},
];

/** Editors that run inside a terminal: opened in the terminal the user picked. */
export const TERMINAL_EDITORS: { id: string; name: string; commands: string[] }[] = [
	{ id: "neovim", name: "Neovim", commands: ["nvim"] },
	{ id: "vim", name: "Vim", commands: ["vim"] },
	{ id: "helix", name: "Helix", commands: ["hx", "helix"] },
];

/** How a target starts. The file manager has none: it opens through the shell. */
interface Launch {
	command: string;
	args: (dir: string) => string[];
	/** A terminal only: its arguments to start in `dir` running `command`. */
	run?: (dir: string, command: readonly string[]) => string[];
}

interface Entry {
	target: OpenTarget;
	launch?: Launch;
	/** A terminal editor: its CLI, run inside the chosen terminal. */
	terminalEditor?: string;
	iconPath?: string;
}

export interface OpenInDeps {
	platform: Platform;
	env: NodeJS.ProcessEnv;
	homeDir: string;
	launch: (command: string, args: readonly string[], cwd: string) => Promise<void>;
	/** Opens a folder in the system file manager. */
	openDirectory: (dir: string) => Promise<void>;
	readPreference: () => Promise<string | null>;
	writePreference: (id: string) => Promise<void>;
	/** The terminal terminal editors (Neovim, …) run in. */
	readTerminalPreference?: () => Promise<string | null>;
	writeTerminalPreference?: (id: string) => Promise<void>;
	/** An app's icon as a PNG data URL. */
	readIcon?: (appPath: string) => Promise<string>;
	isExecutable?: (candidate: string) => boolean;
	isDirectory?: (candidate: string) => boolean;
	listDir?: (dir: string) => string[];
	/** The first bytes of a file, or undefined when unreadable. */
	readFileHead?: (file: string) => string | undefined;
	logError?: (message: string, error: unknown) => void;
	/** For tests. */
	now?: () => number;
}

/** How long a scan of the installed apps is reused. */
const SCAN_TTL_MS = 30_000;

export function createOpenIn(deps: OpenInDeps) {
	const api = deps.platform === "win32" ? path.win32 : path.posix;
	const isExecutable = deps.isExecutable ?? ((p: string) => defaultIsExecutable(p, deps.platform));
	const isDirectory = deps.isDirectory ?? defaultIsDirectory;
	const listDir = deps.listDir ?? defaultListDir;
	const readFileHead = deps.readFileHead ?? defaultReadFileHead;
	const now = deps.now ?? Date.now;
	const env = deps.env;

	const searchDirs = (): string[] => {
		const fromPath = (env.PATH ?? env.Path ?? "").split(api.delimiter).filter(Boolean);
		if (deps.platform === "darwin") return [...fromPath, "/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];
		if (deps.platform === "linux") return [...fromPath, "/usr/local/bin", "/usr/bin"];
		return fromPath;
	};

	/** Windows runs only these; a bare file beside a `.cmd` is a shell script for Git Bash or WSL. */
	const executableNames = (command: string): string[] => {
		if (deps.platform !== "win32" || api.extname(command)) return [command];
		const runnable = new Set([".com", ".exe", ".bat", ".cmd"]);
		const extensions = (env.PATHEXT || ".COM;.EXE;.BAT;.CMD")
			.split(";")
			.map((e) => e.toLowerCase())
			.filter((e) => runnable.has(e));
		return extensions.map((e) => command + e);
	};

	const findIn = (command: string, dirs: readonly string[], skip?: (p: string) => boolean): string | undefined => {
		for (const dir of dirs) {
			for (const name of executableNames(command)) {
				const candidate = api.join(dir, name);
				if (isExecutable(candidate) && !skip?.(candidate)) return candidate;
			}
		}
		return undefined;
	};

	const winRoot = (token: string): string | undefined => {
		if (token === LOCAL_PROGRAMS) return env.LOCALAPPDATA ? path.win32.join(env.LOCALAPPDATA, "Programs") : undefined;
		if (token === PROGRAM_FILES) return env.ProgramFiles || env.PROGRAMFILES;
		if (token === PROGRAM_FILES_X86) return env["ProgramFiles(x86)"] || env["PROGRAMFILES(X86)"];
		return undefined;
	};

	/** Concrete folders for `winDirs`, versioned (`*`) folders newest first. */
	const expandWinDirs = (patterns: readonly string[][]): string[] =>
		patterns.flatMap(([rootToken, ...segments]) => {
			const root = rootToken ? winRoot(rootToken) : undefined;
			if (!root) return [];
			let dirs = [root];
			for (const segment of segments) {
				if (!segment.endsWith("*")) {
					dirs = dirs.map((d) => path.win32.join(d, segment));
					continue;
				}
				const prefix = segment.slice(0, -1).toLowerCase();
				dirs = dirs.flatMap((d) =>
					listDir(d)
						.filter((name) => name.toLowerCase().startsWith(prefix))
						.sort((a, b) => b.localeCompare(a, undefined, { numeric: true }))
						.map((name) => path.win32.join(d, name))
						.filter(isDirectory),
				);
			}
			return dirs;
		});

	/** The app's own .exe beside a CLI or up to three folders above it. */
	const findWinExe = (cli: string, names: readonly string[] | undefined): string | undefined => {
		if (!names?.length) return undefined;
		let dir = path.win32.dirname(cli);
		for (let depth = 0; depth < 4; depth++) {
			for (const name of names) {
				const candidate = path.win32.join(dir, name);
				if (isExecutable(candidate)) return candidate;
			}
			const parent = path.win32.dirname(dir);
			if (parent === dir) break;
			dir = parent;
		}
		return undefined;
	};

	const macBundle = (names: readonly string[] | undefined): string | undefined =>
		(names ?? [])
			.flatMap((name) => ["/Applications", path.posix.join(deps.homeDir, "Applications")].map((root) => path.posix.join(root, `${name}.app`)))
			.find(isDirectory);

	const resolveEditor = (candidate: EditorCandidate): Entry | undefined => {
		if (candidate.platforms && !candidate.platforms.includes(deps.platform)) return undefined;
		const target: OpenTarget = { id: candidate.id, name: candidate.name, kind: "editor" };
		const fromCli = (cli: string): Entry => {
			if (deps.platform === "win32") {
				const exe = findWinExe(cli, candidate.winExe);
				return { target, launch: { command: exe ?? cli, args: (dir) => [dir] }, iconPath: exe ?? cli };
			}
			const bundle = deps.platform === "darwin" ? macBundle(candidate.macApps) : undefined;
			return { target, launch: { command: cli, args: (dir) => [dir] }, iconPath: bundle ?? cli };
		};
		// The Cursor Agent CLI installs a `cursor` shim that only runs `cursor agent`.
		const skip = candidate.id === "cursor" ? (p: string) => readFileHead(p)?.includes("No Cursor IDE installation found") === true : undefined;
		for (const command of candidate.commands) {
			const cli = findIn(command, searchDirs(), skip);
			if (cli) return fromCli(cli);
		}
		if (deps.platform === "win32" && candidate.winDirs) {
			const dirs = expandWinDirs(candidate.winDirs);
			for (const command of candidate.commands) {
				const cli = findIn(command, dirs);
				if (cli) return fromCli(cli);
			}
		}
		if (deps.platform === "darwin") {
			const bundle = macBundle(candidate.macApps);
			if (bundle) return { target, launch: { command: "/usr/bin/open", args: (dir) => ["-a", bundle, dir] }, iconPath: bundle };
		}
		return undefined;
	};

	const fileManager = (): Entry => ({
		target: {
			id: "file-manager",
			name: deps.platform === "darwin" ? "Finder" : deps.platform === "win32" ? "File Explorer" : "File Manager",
			kind: "file_manager",
		},
		iconPath:
			deps.platform === "darwin"
				? "/System/Library/CoreServices/Finder.app"
				: deps.platform === "win32"
					? path.win32.join(env.SystemRoot || env.windir || "C:\\Windows", "explorer.exe")
					: undefined,
	});

	const resolveTerminals = (): Entry[] => {
		const terminal = (id: string, name: string, launch: Launch, iconPath?: string): Entry => ({
			target: { id, name, kind: "terminal", ...(launch.run ? { runsEditors: true } : {}) },
			launch,
			iconPath,
		});
		if (deps.platform === "win32") {
			const wt =
				findIn("wt", searchDirs()) ??
				(env.LOCALAPPDATA ? [path.win32.join(env.LOCALAPPDATA, "Microsoft", "WindowsApps", "wt.exe")].find(isExecutable) : undefined);
			if (wt) {
				return [
					terminal("windows-terminal", "Windows Terminal", { command: wt, args: (dir) => ["-d", dir], run: (dir, command) => ["-d", dir, ...command] }, wt),
				];
			}
			// `start` gives the prompt a console of its own; it starts in the
			// launch's working folder, so the path never passes through cmd.exe.
			const comspec = env.ComSpec || env.COMSPEC || "cmd.exe";
			return [terminal("command-prompt", "Command Prompt", { command: comspec, args: () => ["/d", "/s", "/v:off", "/c", `"start "" "${comspec}""`] }, comspec)];
		}
		if (deps.platform === "darwin") {
			const apps: [string, string, string][] = [
				["terminal", "Terminal", "/System/Applications/Utilities/Terminal.app"],
				["iterm2", "iTerm2", "iTerm.app"],
				["ghostty", "Ghostty", "Ghostty.app"],
				["warp", "Warp", "Warp.app"],
			];
			return apps.flatMap(([id, name, app]) => {
				const bundle = app.startsWith("/")
					? app
					: ["/Applications", path.posix.join(deps.homeDir, "Applications")].map((root) => path.posix.join(root, app)).find(isDirectory);
				if (!bundle || !isDirectory(bundle)) return [];
				// Only Ghostty takes a command through `open`; the others need AppleScript.
				const run = id === "ghostty" ? (dir: string, command: readonly string[]) => ["-na", bundle, "--args", `--working-directory=${dir}`, "-e", ...command] : undefined;
				return [terminal(id, name, { command: "/usr/bin/open", args: (dir) => ["-a", bundle, dir], ...(run ? { run } : {}) }, bundle)];
			});
		}
		// Each: how it opens in a folder, then the separator before a command to run there.
		const linux: [string, string, string, (dir: string) => string[], string[]][] = [
			["gnome-terminal", "GNOME Terminal", "gnome-terminal", (dir) => [`--working-directory=${dir}`], ["--"]],
			["konsole", "Konsole", "konsole", (dir) => ["--workdir", dir], ["-e"]],
			["xfce4-terminal", "Xfce Terminal", "xfce4-terminal", (dir) => [`--working-directory=${dir}`], ["-x"]],
			["ghostty", "Ghostty", "ghostty", (dir) => [`--working-directory=${dir}`], ["-e"]],
			["kitty", "kitty", "kitty", (dir) => ["--directory", dir], []],
			["alacritty", "Alacritty", "alacritty", (dir) => ["--working-directory", dir], ["-e"]],
			["wezterm", "WezTerm", "wezterm", (dir) => ["start", "--cwd", dir], ["--"]],
			["foot", "foot", "foot", (dir) => [`--working-directory=${dir}`], []],
		];
		const found = linux.flatMap(([id, name, command, args, exec]) => {
			const resolved = findIn(command, searchDirs());
			return resolved ? [terminal(id, name, { command: resolved, args, run: (dir, cmd) => [...args(dir), ...exec, ...cmd] })] : [];
		});
		if (found.length) return found;
		const generic = findIn("x-terminal-emulator", searchDirs());
		return generic ? [terminal("terminal", "Terminal", { command: generic, args: () => [], run: (_dir, cmd) => ["-e", ...cmd] })] : [];
	};

	let scan: { at: number; entries: Entry[] } | undefined;
	const entries = (fresh = false): Entry[] => {
		if (!fresh && scan && now() - scan.at < SCAN_TTL_MS) return scan.entries;
		const editors = EDITORS.flatMap((c) => {
			const entry = resolveEditor(c);
			return entry ? [entry] : [];
		});
		const terminals = resolveTerminals();
		// Shown only when a terminal can run them.
		const terminalEditors = terminals.some((t) => t.launch?.run)
			? TERMINAL_EDITORS.flatMap(({ id, name, commands }) => {
					const cli = commands.map((c) => findIn(c, searchDirs())).find(Boolean);
					return cli ? [{ target: { id, name, kind: "editor", inTerminal: true }, terminalEditor: cli, iconPath: cli } satisfies Entry] : [];
				})
			: [];
		scan = { at: now(), entries: [...editors, ...terminalEditors, fileManager(), ...terminals] };
		return scan.entries;
	};

	const icons = new Map<string, Promise<string | undefined>>();
	const iconFor = (iconPath: string | undefined): Promise<string | undefined> => {
		if (!iconPath || !deps.readIcon) return Promise.resolve(undefined);
		let icon = icons.get(iconPath);
		if (!icon) {
			icon = deps
				.readIcon(iconPath)
				.then((data) => (/^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/.test(data) ? data : undefined))
				.catch(() => undefined);
			icons.set(iconPath, icon);
		}
		return icon;
	};

	/** The terminal terminal editors run in: the chosen one while it can, else the first that can. */
	const hostTerminal = (all: Entry[], terminalId: string | null): Entry | undefined => {
		const hosts = all.filter((e) => e.target.kind === "terminal" && e.launch?.run);
		return hosts.find((e) => e.target.id === terminalId) ?? hosts[0];
	};
	const readTerminalId = () => deps.readTerminalPreference?.().catch(() => null) ?? Promise.resolve(null);

	const defaultTarget = (all: Entry[], preferredId: string | null) =>
		all.find((e) => e.target.id === preferredId) ?? all.find((e) => e.target.kind === "editor") ?? all.find((e) => e.target.kind === "file_manager");

	return {
		/** The installed apps with their icons, and the one used last. */
		async list(): Promise<OpenTargets> {
			const all = entries();
			const targets = await Promise.all(
				all.map(async (e) => {
					const iconDataUrl = await iconFor(e.iconPath);
					return iconDataUrl ? { ...e.target, iconDataUrl } : e.target;
				}),
			);
			const preferredId = await deps.readPreference().catch(() => null);
			const terminalId = hostTerminal(all, await readTerminalId())?.target.id ?? null;
			return { targets, preferredId: preferredId && all.some((e) => e.target.id === preferredId) ? preferredId : null, terminalId };
		},

		/** Makes `targetId` the button's app without opening anything. */
		async setPreferred(targetId: string): Promise<void> {
			if (!entries().some((e) => e.target.id === targetId)) throw new Error("That app is not installed any more.");
			await deps.writePreference(targetId);
		},

		/** Picks the terminal terminal editors run in. */
		async setTerminal(terminalId: string): Promise<void> {
			const host = hostTerminal(entries(), terminalId);
			if (host?.target.id !== terminalId) throw new Error("That terminal cannot run an editor.");
			if (!deps.writeTerminalPreference) return;
			await deps.writeTerminalPreference(terminalId);
		},

		/** Opens `dir` in `targetId`, or in the app used last; remembers the choice. */
		async open(targetId: string | undefined, dir: string): Promise<OpenTarget> {
			const preferredId = targetId ? null : await deps.readPreference().catch(() => null);
			const pick = (all: Entry[]) => (targetId ? all.find((e) => e.target.id === targetId) : defaultTarget(all, preferredId));
			// A cached scan may predate an install or an uninstall: look again before failing.
			const stale = (e: Entry | undefined) => {
				const command = e?.terminalEditor ?? e?.launch?.command;
				return !e || (command !== undefined && !isExecutable(command) && !isDirectory(command));
			};
			let all = entries();
			let entry = pick(all);
			if (stale(entry)) entry = pick((all = entries(true)));
			if (!entry) throw new Error(targetId ? "That app is not installed any more." : "No app to open the worktree in was found.");
			const { target } = entry;
			let launch = entry.launch;
			if (entry.terminalEditor) {
				const host = hostTerminal(all, await readTerminalId());
				if (!host?.launch?.run) throw new Error(`No terminal to run ${target.name} in was found.`);
				const { command, run } = host.launch;
				const editor = entry.terminalEditor;
				launch = { command, args: (d) => run(d, [editor, d]) };
			}
			try {
				// Windows Terminal reads `;` as the start of another tab's command line.
				if (entry.terminalEditor && deps.platform === "win32" && dir.includes(";")) {
					throw new Error("this folder's name cannot be passed safely to the terminal");
				}
				if (!launch) await deps.openDirectory(dir);
				else {
					const args = launch.args(dir);
					// A .cmd shim runs through cmd.exe, which expands %VAR% even inside quotes.
					if (spawnSpec(launch.command, args, deps.platform, env).viaCmd && args.some((a) => a.includes(dir)) && /[%"]/.test(dir)) {
						throw new Error("this folder's name cannot be passed safely to its launcher");
					}
					await deps.launch(launch.command, args, dir);
				}
			} catch (error) {
				deps.logError?.(`could not open ${target.id}`, error);
				const reason = error instanceof Error && error.message ? `: ${error.message}` : "";
				throw new Error(`Could not open ${target.name}${reason}.`);
			}
			await deps.writePreference(target.id).catch((error) => deps.logError?.("could not save the open-in choice", error));
			return target;
		},
	};
}

export type OpenIn = ReturnType<typeof createOpenIn>;

function defaultIsExecutable(candidate: string, platform: Platform): boolean {
	try {
		const stat = statSync(candidate);
		return stat.isFile() && (platform === "win32" || (stat.mode & constants.X_OK) !== 0);
	} catch {
		// Windows app execution aliases (WindowsApps\wt.exe) are reparse points
		// that stat cannot follow, though they run.
		if (platform !== "win32") return false;
		try {
			return !lstatSync(candidate).isDirectory();
		} catch {
			return false;
		}
	}
}

function defaultIsDirectory(candidate: string): boolean {
	try {
		return statSync(candidate).isDirectory();
	} catch {
		return false;
	}
}

function defaultListDir(dir: string): string[] {
	try {
		return readdirSync(dir);
	} catch {
		return [];
	}
}

function defaultReadFileHead(file: string): string | undefined {
	let fd: number | undefined;
	try {
		fd = openSync(file, "r");
		const buffer = Buffer.alloc(4096);
		return buffer.toString("utf8", 0, readSync(fd, buffer, 0, buffer.length, 0));
	} catch {
		return undefined;
	} finally {
		if (fd !== undefined) closeSync(fd);
	}
}
