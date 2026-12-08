import type { ForgeConfig } from "@electron-forge/shared-types";
import { VitePlugin } from "@electron-forge/plugin-vite";

// Development only for now: `npm start` runs the app against a locally built
// `aors`. Packaging (bundling the daemon binary, installers) comes in a later
// phase.
const config: ForgeConfig = {
	packagerConfig: {
		name: "orc",
		executableName: "orc",
		asar: true,
		// The packager adds the platform's extension (.ico on Windows, .png
		// on Linux). macOS needs an .icns, which is not made yet.
		icon: "assets/icon",
		// The window and taskbar icon at runtime; see windowIconPath() in main.ts.
		extraResource: ["assets/icon.png", "assets/icon.ico"],
	},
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
