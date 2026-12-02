// @vitest-environment node
// forgejo: fork builds (AO_FORK_BUILD=1) ignore upstream's desktop version
// floor, which would otherwise call a fork build unsupported and send the user
// to upstream's downloads. The harness mirrors desktop-version-floor.test.ts
// (upstream test files stay untouched in this fork).
import { afterEach, describe, expect, it, vi } from "vitest";

describe("checkDesktopVersionFloor in fork builds", () => {
	afterEach(() => {
		vi.unstubAllEnvs();
		vi.unstubAllGlobals();
		vi.restoreAllMocks();
		vi.resetModules();
	});

	async function importModule(forkBuild: boolean) {
		vi.stubEnv("AO_FORK_BUILD", forkBuild ? "1" : "");
		const dialog = { showMessageBox: vi.fn(() => Promise.resolve({ response: 1 })) };
		vi.doMock("electron", () => ({
			app: { isPackaged: true, getVersion: () => "0.15.8-forgejo.1", quit: vi.fn() },
			dialog,
			shell: { openExternal: vi.fn(() => Promise.resolve()) },
		}));
		// Upstream raised its floor past the fork's version.
		const fetchMock = vi.fn(async () => ({
			ok: true,
			status: 200,
			json: async () => ({ min: "99.0.0", latest: "99.0.0" }),
		}) as unknown as Response);
		vi.stubGlobal("fetch", fetchMock);
		const mod = await import("./desktop-version-floor");
		return { mod, dialog, fetchMock };
	}

	it("control: an upstream build below the floor is told to update", async () => {
		const { mod, dialog, fetchMock } = await importModule(false);
		await mod.checkDesktopVersionFloor({ quit: vi.fn() });
		expect(fetchMock).toHaveBeenCalled();
		expect(dialog.showMessageBox).toHaveBeenCalledWith(expect.objectContaining({ title: "Update Required" }));
	});

	it("a fork build never fetches upstream's floor or shows its dialog", async () => {
		const { mod, dialog, fetchMock } = await importModule(true);
		await mod.checkDesktopVersionFloor({ quit: vi.fn() });
		expect(fetchMock).not.toHaveBeenCalled();
		expect(dialog.showMessageBox).not.toHaveBeenCalled();
	});
});
