import path from "node:path";
import { MakerBase, type MakerOptions } from "@electron-forge/maker-base";
import type { ForgePlatform } from "@electron-forge/shared-types";

// A Windows NSIS installer, a slim copy of the old app's
// frontend/makers/maker-nsis.ts (in the legacy/agent-orchestrator
// submodule): Electron Forge has no NSIS maker, so this
// bridges to electron-builder's `buildForge` (whose Forge v5 function API
// Forge 7's class-based loader cannot load directly). Code signing is left
// out until orc has a certificate; builds are unsigned.

export type MakerNSISConfig = {
	/** electron-builder appId; also the shortcut's AppUserModelID. */
	appId: string;
	/** Display name for the installer, shortcuts and Windows Apps. */
	productName: string;
	/**
	 * The packaged binary's name without ".exe"; must match Forge's
	 * packagerConfig.executableName, or the shortcuts point at a missing exe.
	 */
	executableName: string;
	/** The Windows .ico for the installer and uninstaller. */
	icon?: string;
	/** Extra electron-builder `nsis` options, merged over the defaults. */
	nsis?: Record<string, unknown>;
};

export default class MakerNSIS extends MakerBase<MakerNSISConfig> {
	name = "nsis";
	defaultPlatforms: ForgePlatform[] = ["win32"];

	isSupportedOnCurrentPlatform(): boolean {
		return true;
	}

	async make({ dir, targetArch }: MakerOptions): Promise<string[]> {
		const { buildForge } = await import("app-builder-lib");
		const cfg = this.config;
		// buildForge's own layout (<dir>/../make), where Forge expects artifacts.
		const output = path.join(path.dirname(path.resolve(dir)), "make");
		return buildForge(
			{ dir },
			{
				win: [`nsis:${targetArch}`],
				config: {
					appId: cfg.appId,
					productName: cfg.productName,
					directories: { output },
					// The release workflow uploads with `gh release`; null stops
					// electron-builder from inferring a GitHub publish target.
					publish: null,
					win: { executableName: cfg.executableName, ...(cfg.icon ? { icon: cfg.icon } : {}) },
					nsis: {
						// A wizard rather than a silent one-click install: per-user by
						// default (no admin prompt), installation folder can be changed.
						oneClick: false,
						perMachine: false,
						allowToChangeInstallationDirectory: true,
						createDesktopShortcut: true,
						createStartMenuShortcut: true,
						...cfg.nsis,
					},
				},
			},
		);
	}
}
