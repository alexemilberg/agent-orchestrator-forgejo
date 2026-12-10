import { readdirSync, rmSync } from "node:fs";
import path from "node:path";
import type { ForgeConfig } from "@electron-forge/shared-types";
import { VitePlugin } from "@electron-forge/plugin-vite";
import MakerAppImage from "./makers/maker-appimage";
import MakerNSIS from "./makers/maker-nsis";
import { APP_ID } from "./src/shared/app-id";

// `npm start` runs the app against a locally built `aors`. `npm run package`
// and `npm run make` first run scripts/prepare-package.mjs, which builds what
// a packaged app carries in its resources folder: the release `aors`, which
// also drives Claude Code (`aors claude-acp`; see resolveDaemonBinary in
// src/main/daemon-protocol.ts). No Node runtime is bundled. Releases are made by
// .github/workflows/rust-release.yml, for Windows x64 and Linux x64.
const rustDir = path.resolve(__dirname, "..");
const daemon = path.join(rustDir, "target", "release", process.platform === "win32" ? "aors.exe" : "aors");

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
		// main.ts) and the daemon.
		extraResource: ["assets/icon.png", "assets/icon.ico", daemon],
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
		// One self-contained, self-updating executable for any distribution.
		// App state stays in ~/.ao/rust.
		new MakerAppImage(
			{
				appId: APP_ID,
				productName: "orc",
				executableName: "orc",
				icon: "assets/icon.png",
				appImage: { artifactName: "orc-${version}-linux-x86_64.${ext}" },
			},
			["linux"],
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
