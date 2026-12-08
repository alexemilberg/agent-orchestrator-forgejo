import { defineConfig } from "vite";

export default defineConfig({
	define: {
		// "owner/repo" whose orc-v* releases the packaged app updates from (see
		// src/main/updater.ts). The release workflow sets it; other builds
		// leave it empty, which keeps the updater off.
		"process.env.ORC_RELEASE_REPO": JSON.stringify(process.env.ORC_RELEASE_REPO ?? ""),
	},
});
