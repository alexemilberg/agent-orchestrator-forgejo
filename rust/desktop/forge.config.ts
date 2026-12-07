import type { ForgeConfig } from "@electron-forge/shared-types";
import { VitePlugin } from "@electron-forge/plugin-vite";

// Development only for now: `npm start` runs the app against a locally built
// `aors`. Packaging (bundling the daemon binary, installers) comes in a later
// phase.
const config: ForgeConfig = {
	packagerConfig: {
		name: "Orchestrator (Rust preview)",
		executableName: "aors-desktop",
		asar: true,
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
