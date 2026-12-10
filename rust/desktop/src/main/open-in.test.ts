import path from "node:path";
import { describe, expect, it, vi } from "vitest";
import { createOpenIn, type OpenInDeps } from "./open-in";

/** A fake disk: files and folders by path, with listing derived from them. */
function fakeFs(platform: NodeJS.Platform, files: string[], dirs: string[] = []) {
	const api = platform === "win32" ? path.win32 : path.posix;
	const norm = (p: string) => (platform === "win32" ? p.toLowerCase() : p);
	const fileSet = new Set(files.map(norm));
	const dirSet = new Set(dirs.map(norm));
	for (const p of [...files, ...dirs]) {
		for (let d = api.dirname(p); d !== api.dirname(d); d = api.dirname(d)) dirSet.add(norm(d));
	}
	return {
		isExecutable: (p: string) => fileSet.has(norm(p)),
		isDirectory: (p: string) => dirSet.has(norm(p)),
		listDir: (dir: string) => {
			const names = new Set<string>();
			for (const p of [...files, ...dirs]) {
				if (norm(api.dirname(p)) === norm(dir)) names.add(api.basename(p));
				for (let d = api.dirname(p); d !== api.dirname(d); d = api.dirname(d)) {
					if (norm(api.dirname(d)) === norm(dir)) names.add(api.basename(d));
				}
			}
			return [...names];
		},
	};
}

function setup(platform: NodeJS.Platform, env: NodeJS.ProcessEnv, files: string[], dirs: string[] = [], extra: Partial<OpenInDeps> = {}) {
	let preference: string | null = null;
	const launch = vi.fn<OpenInDeps["launch"]>(async () => {});
	const openDirectory = vi.fn<OpenInDeps["openDirectory"]>(async () => {});
	const openIn = createOpenIn({
		platform,
		env,
		homeDir: platform === "win32" ? "C:\\Users\\me" : "/Users/me",
		launch,
		openDirectory,
		readPreference: async () => preference,
		writePreference: async (id) => {
			preference = id;
		},
		readFileHead: () => "",
		...fakeFs(platform, files, dirs),
		...extra,
	});
	return { openIn, launch, openDirectory, preference: () => preference };
}

const WIN_ENV = {
	PATH: "C:\\Users\\me\\AppData\\Local\\Programs\\cursor\\resources\\app\\bin;C:\\Windows\\system32",
	PATHEXT: ".COM;.EXE;.BAT;.CMD;.VBS;.JS",
	LOCALAPPDATA: "C:\\Users\\me\\AppData\\Local",
	ProgramFiles: "C:\\Program Files",
	SystemRoot: "C:\\Windows",
	ComSpec: "C:\\Windows\\system32\\cmd.exe",
};
const CURSOR = "C:\\Users\\me\\AppData\\Local\\Programs\\cursor";

describe("open in, on Windows", () => {
	it("launches an editor's own exe rather than its .cmd shim", async () => {
		const { openIn, launch } = setup("win32", WIN_ENV, [`${CURSOR}\\resources\\app\\bin\\cursor.cmd`, `${CURSOR}\\resources\\app\\bin\\cursor`, `${CURSOR}\\Cursor.exe`]);
		const { targets } = await openIn.list();
		expect(targets.map((t) => t.id)).toEqual(["cursor", "file-manager", "command-prompt"]);
		await openIn.open("cursor", "D:\\work\\tree");
		expect(launch).toHaveBeenCalledWith(`${CURSOR}\\Cursor.exe`, ["D:\\work\\tree"], "D:\\work\\tree");
	});

	it("does not count an extension-less shell script as runnable", async () => {
		const { openIn } = setup("win32", WIN_ENV, [`${CURSOR}\\resources\\app\\bin\\cursor`]);
		expect((await openIn.list()).targets.map((t) => t.id)).not.toContain("cursor");
	});

	it("finds editors off PATH in their install folders, newest version first", async () => {
		const { openIn, launch } = setup("win32", { ...WIN_ENV, PATH: "" }, [
			"C:\\Program Files\\JetBrains\\IntelliJ IDEA 2024.1\\bin\\idea64.exe",
			"C:\\Program Files\\JetBrains\\IntelliJ IDEA 2025.2\\bin\\idea64.exe",
			"C:\\Program Files\\JetBrains\\IntelliJ IDEA 2025.2\\bin\\idea.bat",
			"C:\\Program Files\\Microsoft Visual Studio\\2022\\Community\\Common7\\IDE\\devenv.exe",
			"C:\\Users\\me\\AppData\\Local\\Programs\\Microsoft VS Code\\bin\\code.cmd",
			"C:\\Users\\me\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe",
		]);
		const { targets } = await openIn.list();
		expect(targets.filter((t) => t.kind === "editor").map((t) => t.id)).toEqual(["vscode", "intellij", "visual-studio"]);
		await openIn.open("intellij", "D:\\tree");
		expect(launch).toHaveBeenLastCalledWith("C:\\Program Files\\JetBrains\\IntelliJ IDEA 2025.2\\bin\\idea64.exe", ["D:\\tree"], "D:\\tree");
		await openIn.open("visual-studio", "D:\\tree");
		expect(launch).toHaveBeenLastCalledWith("C:\\Program Files\\Microsoft Visual Studio\\2022\\Community\\Common7\\IDE\\devenv.exe", ["D:\\tree"], "D:\\tree");
	});

	it("opens Windows Terminal in the folder, or a Command Prompt that starts there", async () => {
		const wt = setup("win32", WIN_ENV, ["C:\\Users\\me\\AppData\\Local\\Microsoft\\WindowsApps\\wt.exe"]);
		await wt.openIn.open("windows-terminal", "D:\\tree");
		expect(wt.launch).toHaveBeenCalledWith("C:\\Users\\me\\AppData\\Local\\Microsoft\\WindowsApps\\wt.exe", ["-d", "D:\\tree"], "D:\\tree");

		const cmd = setup("win32", WIN_ENV, []);
		await cmd.openIn.open("command-prompt", "D:\\%TEMP%");
		// The folder is only the working directory: it never passes through cmd.exe.
		const [command, args, cwd] = cmd.launch.mock.calls[0]!;
		expect(command).toBe(WIN_ENV.ComSpec);
		expect(args.join(" ")).not.toContain("TEMP");
		expect(cwd).toBe("D:\\%TEMP%");
	});

	it("refuses a folder cmd.exe would expand when only a .cmd shim exists", async () => {
		const { openIn, launch } = setup("win32", WIN_ENV, [`${CURSOR}\\resources\\app\\bin\\cursor.cmd`]);
		await expect(openIn.open("cursor", "D:\\%USERNAME%\\tree")).rejects.toThrow(/Could not open Cursor: .*cannot be passed safely/);
		expect(launch).not.toHaveBeenCalled();
	});
});

describe("open in, the remembered app", () => {
	it("opens the app used last, and only reports it while it is installed", async () => {
		const { openIn, launch, preference } = setup("linux", { PATH: "/usr/bin" }, ["/usr/bin/code", "/usr/bin/zed", "/usr/bin/kitty"]);
		expect((await openIn.list()).preferredId).toBeNull();
		await openIn.open(undefined, "/tree");
		expect(launch).toHaveBeenLastCalledWith("/usr/bin/code", ["/tree"], "/tree");

		await openIn.open("zed", "/tree");
		expect(preference()).toBe("zed");
		expect((await openIn.list()).preferredId).toBe("zed");
		await openIn.open(undefined, "/tree");
		expect(launch).toHaveBeenLastCalledWith("/usr/bin/zed", ["/tree"], "/tree");
	});

	it("does not remember an app that failed to open", async () => {
		const { openIn, preference } = setup("linux", { PATH: "/usr/bin" }, ["/usr/bin/code"], [], {
			launch: async () => {
				throw new Error("launcher exited with code 1");
			},
		});
		await expect(openIn.open("vscode", "/tree")).rejects.toThrow("Could not open VS Code: launcher exited with code 1.");
		expect(preference()).toBeNull();
	});

	it("opens the file manager through the shell", async () => {
		const { openIn, openDirectory, launch } = setup("linux", { PATH: "/usr/bin" }, []);
		await openIn.open("file-manager", "/tree");
		expect(openDirectory).toHaveBeenCalledWith("/tree");
		expect(launch).not.toHaveBeenCalled();
	});

	it("reports an app that is not installed", async () => {
		const { openIn } = setup("linux", { PATH: "/usr/bin" }, []);
		await expect(openIn.open("cursor", "/tree")).rejects.toThrow("That app is not installed any more.");
	});
});

describe("open in, on macOS and Linux", () => {
	it("opens an app bundle without a CLI through `open -a`", async () => {
		const { openIn, launch } = setup("darwin", { PATH: "/usr/bin" }, [], ["/Applications/Cursor.app", "/System/Applications/Utilities/Terminal.app"]);
		const { targets } = await openIn.list();
		expect(targets.map((t) => t.id)).toEqual(["cursor", "file-manager", "terminal"]);
		await openIn.open("cursor", "/tree");
		expect(launch).toHaveBeenCalledWith("/usr/bin/open", ["-a", "/Applications/Cursor.app", "/tree"], "/tree");
	});

	it("skips the Cursor Agent CLI's `cursor` shim", async () => {
		const { openIn } = setup("linux", { PATH: "/home/me/.local/bin" }, ["/home/me/.local/bin/cursor"], [], {
			readFileHead: () => 'echo "No Cursor IDE installation found"',
		});
		expect((await openIn.list()).targets.map((t) => t.id)).not.toContain("cursor");
	});

	it("opens each installed terminal in the folder", async () => {
		const { openIn, launch } = setup("linux", { PATH: "/usr/bin" }, ["/usr/bin/gnome-terminal", "/usr/bin/kitty"]);
		expect((await openIn.list()).targets.filter((t) => t.kind === "terminal").map((t) => t.id)).toEqual(["gnome-terminal", "kitty"]);
		await openIn.open("kitty", "/tree");
		expect(launch).toHaveBeenCalledWith("/usr/bin/kitty", ["--directory", "/tree"], "/tree");
	});
});

describe("open in, icons", () => {
	it("keeps only PNG data URLs and reads each app's icon once", async () => {
		const readIcon = vi.fn(async (p: string) => (p.endsWith("code") ? "data:image/png;base64,AAAA" : "not an icon"));
		const { openIn } = setup("linux", { PATH: "/usr/bin" }, ["/usr/bin/code", "/usr/bin/kitty"], [], { readIcon });
		await openIn.list();
		const { targets } = await openIn.list();
		expect(targets.find((t) => t.id === "vscode")?.iconDataUrl).toBe("data:image/png;base64,AAAA");
		expect(targets.find((t) => t.id === "kitty")?.iconDataUrl).toBeUndefined();
		expect(readIcon.mock.calls.filter(([p]) => p === "/usr/bin/code")).toHaveLength(1);
	});
});
