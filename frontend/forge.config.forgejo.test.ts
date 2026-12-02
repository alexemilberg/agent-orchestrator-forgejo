// forgejo: a fork build (AO_FORK_BUILD=1) must install next to upstream's app,
// never over it: its own Windows app id and name (so its own install folder,
// shortcuts and uninstall entry), its own AppImage identity and updater cache,
// and no deb/rpm packages (they would claim upstream's /usr paths).
// forge.config.test.ts keeps covering upstream's identity.
import { afterEach, describe, expect, it, vi } from "vitest";

async function loadConfig(forkBuild: boolean) {
	vi.stubEnv("AO_FORK_BUILD", forkBuild ? "1" : "");
	vi.resetModules();
	const { default: MakerNSIS } = await import("./makers/maker-nsis");
	const { default: MakerAppImage } = await import("./makers/maker-appimage");
	const { default: config } = await import("./forge.config");
	const makers = config.makers ?? [];
	const nsis = makers.find((maker) => maker instanceof MakerNSIS);
	const appImage = makers.find((maker) => maker instanceof MakerAppImage);
	// Makers resolve .config in prepareConfig (as forge.config.test.ts does).
	await nsis?.prepareConfig("x64");
	await appImage?.prepareConfig("x64");
	const packageMakers = makers
		.map((maker) => (maker as { name?: unknown }).name)
		.filter((name) => name === "@electron-forge/maker-deb" || name === "@electron-forge/maker-rpm");
	return { config, nsis, appImage, packageMakers };
}

describe("fork build identity", () => {
	afterEach(() => {
		vi.unstubAllEnvs();
		vi.resetModules();
	});

	it("control: an upstream build keeps upstream's identity and packages", async () => {
		const { nsis, packageMakers } = await loadConfig(false);
		expect(nsis?.config.appId).toBe("dev.agent-orchestrator.desktop");
		expect(nsis?.config.productName).toBe("Orchestrator.inc");
		expect(packageMakers).toEqual(["@electron-forge/maker-deb", "@electron-forge/maker-rpm"]);
	});

	it("installs as Orchestrator Forgejo with its own app id", async () => {
		const { config, nsis, appImage, packageMakers } = await loadConfig(true);
		expect(nsis?.config.appId).toBe("dev.agent-orchestrator.forgejo");
		expect(nsis?.config.productName).toBe("Orchestrator Forgejo");
		expect(appImage?.config.appId).toBe("dev.agent-orchestrator.forgejo");
		expect(appImage?.config.productName).toBe("Orchestrator Forgejo");
		expect(config.packagerConfig?.win32metadata).toEqual({
			FileDescription: "Orchestrator Forgejo",
			InternalName: "Orchestrator Forgejo",
			ProductName: "Orchestrator Forgejo",
		});
		expect(packageMakers).toEqual([]);
	});
});
