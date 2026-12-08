import { readdirSync, rmSync } from "node:fs";
import path from "node:path";
import type { ForgeConfig } from "@electron-forge/shared-types";
import { VitePlugin } from "@electron-forge/plugin-vite";
import MakerNSIS from "./makers/maker-nsis";
import { APP_ID } from "./src/shared/app-id";

// `npm start` runs the app against a locally built `aors`. `npm run package`
// and `npm run make` first run scripts/prepare-package.mjs, which builds what
// a packaged app carries in its resources folder: the release `aors` and the
// Claude Code ACP adapter, which runs on the app's own Node (see
// resolveDaemonBinary and daemonExtraEnv in src/main/daemon-protocol.ts; so
// Electron's RunAsNode fuse must stay on). Releases are made by
// .github/workflows/rust-release.yml; Windows is the only target for now.
const rustDir = path.resolve(__dirname, "..");
const daemon = path.join(rustDir, "target", "release", process.platform === "win32" ? "aors.exe" : "aors");
// The ACP runtime without its own Node, staged by prepare-package.mjs.
const acpRuntime = path.join(__dirname, ".package", "acp-runtime");

// The app is English-only, so Chromium's other 54 translations (~48 MB) go.
const KEEP_LOCALES = new Set(["en-US.pak"]);

const config: ForgeConfig = {
	packagerConfig: {
		name: "orc",
		executableName: "orc",
		asar: true,
		// The packager adds the platform's extension (.ico on Windows, .png
		// on Linux). macOS needs an .icns, which is not made yet.
		icon: "assets/icon",
		// The window and taskbar icon at runtime (see windowIconPath() in
		// main.ts), the daemon and the ACP adapter.
		extraResource: ["assets/icon.png", "assets/icon.ico", daemon, acpRuntime],
		win32metadata: {
			CompanyName: "orc",
			ProductName: "orc",
			FileDescription: "orc",
		},
	},
	hooks: {
		// Runs on the unpacked Electron, before the app is copied in.
		packageAfterExtract: async (_config, buildPath) => {
			const locales = path.join(buildPath, "locales");
			for (const file of readdirSync(locales)) {
				if (!KEEP_LOCALES.has(file)) rmSync(path.join(locales, file));
			}
		},
	},
	makers: [
		// Installs per user into %LOCALAPPDATA%\Programs\orc by default, with
		// Start menu and desktop shortcuts and an uninstaller. App state stays
		// in ~/.ao/rust (see src/main/daemon-protocol.ts).
		new MakerNSIS(
			{
				appId: APP_ID,
				productName: "orc",
				executableName: "orc",
				icon: "assets/icon.ico",
				nsis: { artifactName: "orc-${version}-windows-x64-setup.${ext}" },
			},
			["win32"],
		),
	],
	plugins: [
		new VitePlugin({
			build: [
				{ entry: "src/main.ts", config: "vite.main.config.ts", target: "main" },
				{ entry: "src/preload.ts", config: "vite.preload.config.ts", target: "preload" },
			],
			renderer: [{ name: "main_window", config: "vite.renderer.config.ts" }],
		}),
	],
};

export default config;
