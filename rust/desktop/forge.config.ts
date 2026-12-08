import path from "node:path";
import type { ForgeConfig } from "@electron-forge/shared-types";
import { MakerZIP } from "@electron-forge/maker-zip";
import { VitePlugin } from "@electron-forge/plugin-vite";

// `npm start` runs the app against a locally built `aors`. `npm run package`
// and `npm run make` first run scripts/prepare-package.mjs, which builds what
// a packaged app carries in its resources folder: the release `aors` and the
// Claude Code ACP runtime (see resolveDaemonBinary and daemonExtraEnv in
// src/main/daemon-protocol.ts). Releases are made by
// .github/workflows/rust-release.yml; Windows is the only target for now.
const rustDir = path.resolve(__dirname, "..");
const daemon = path.join(rustDir, "target", "release", process.platform === "win32" ? "aors.exe" : "aors");
const acpRuntime = path.join(rustDir, "..", "frontend", "resources", "acp-runtime");

const config: ForgeConfig = {
	packagerConfig: {
		name: "orc",
		executableName: "orc",
		asar: true,
		// The packager adds the platform's extension (.ico on Windows, .png
		// on Linux). macOS needs an .icns, which is not made yet.
		icon: "assets/icon",
		// The window and taskbar icon at runtime (see windowIconPath() in
		// main.ts), the daemon and the ACP runtime.
		extraResource: ["assets/icon.png", "assets/icon.ico", daemon, acpRuntime],
		win32metadata: {
			CompanyName: "orc",
			ProductName: "orc",
			FileDescription: "orc",
		},
	},
	// A portable zip: unpack anywhere and run orc.exe.
	makers: [new MakerZIP({}, ["win32"])],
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
