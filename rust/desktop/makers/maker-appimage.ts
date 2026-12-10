import path from "node:path";
import { MakerBase, type MakerOptions } from "@electron-forge/maker-base";
import type { ForgePlatform } from "@electron-forge/shared-types";

// A Linux AppImage, the Linux counterpart of maker-nsis.ts: it bridges to
// electron-builder's `buildForge` the same way. An AppImage is one
// self-contained executable file, so it runs on any distribution without
// installing, and electron-updater's AppImageUpdater can replace it in place
// (no root, no package manager; see src/main/updater.ts). Unsigned.

export type MakerAppImageConfig = {
	/** electron-builder appId. */
	appId: string;
	/** Display name for the desktop entry. */
	productName: string;
	/** The packaged binary's name; must match Forge's packagerConfig.executableName. */
	executableName: string;
	/** A PNG icon for the desktop entry. */
	icon?: string;
	/** The freedesktop.org main category of the desktop entry. */
	category?: string;
	/** Extra electron-builder `appImage` options, merged over the defaults. */
	appImage?: Record<string, unknown>;
};

export default class MakerAppImage extends MakerBase<MakerAppImageConfig> {
	name = "appimage";
	defaultPlatforms: ForgePlatform[] = ["linux"];

	isSupportedOnCurrentPlatform(): boolean {
		return process.platform === "linux";
	}

	async make({ dir, targetArch }: MakerOptions): Promise<string[]> {
		const { buildForge } = await import("app-builder-lib");
		const cfg = this.config;
		// buildForge's own layout (<dir>/../make), where Forge expects artifacts.
		const output = path.join(path.dirname(path.resolve(dir)), "make");
		return buildForge(
			{ dir },
			{
				linux: [`appimage:${targetArch}`],
				config: {
					appId: cfg.appId,
					productName: cfg.productName,
					directories: { output },
					// The release workflow uploads with `gh release`; null stops
					// electron-builder from inferring a GitHub publish target.
					publish: null,
					linux: {
						executableName: cfg.executableName,
						category: cfg.category ?? "Development",
						...(cfg.icon ? { icon: cfg.icon } : {}),
					},
					appImage: { ...cfg.appImage },
				},
			},
		);
	}
}
