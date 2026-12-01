// @vitest-environment node
// forgejo: fork desktop builds (AO_FORK_BUILD=1, see fork-build.ts) must never
// reach an update feed: no automatic checks, no periodic timer, and manual
// check/download/return-home report that updates are off. The harness is a
// trimmed copy of auto-updater.test.ts's importAutoUpdater (upstream test files
// stay untouched in this fork).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import nodePath from "node:path";
import { EventEmitter } from "node:events";

type UpdateSettings = {
	enabled: boolean;
	channel: "latest" | "nightly";
	nightlyAck: boolean;
	feature: { pr: number } | null;
	macDifferentialUpdates?: boolean;
};

const AUTOMATIC_CHECK_INTERVAL_MS = 15 * 60 * 1000;

let stateDir = "";
const hostPlatform = Object.getOwnPropertyDescriptor(process, "platform")!;
beforeEach(() => {
	Object.defineProperty(process, "platform", { value: "linux" });
	stateDir = mkdtempSync(nodePath.join(os.tmpdir(), "ao-updater-fork-"));
});
afterEach(() => {
	Object.defineProperty(process, "platform", hostPlatform);
	vi.unstubAllEnvs();
	vi.restoreAllMocks();
	rmSync(stateDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 25 });
});

async function importAutoUpdater(forkBuild: boolean) {
	vi.resetModules();
	vi.stubEnv("AO_FORK_BUILD", forkBuild ? "1" : "");
	const autoUpdater = {
		on: vi.fn(),
		checkForUpdates: vi.fn(() => Promise.resolve(null)),
		downloadUpdate: vi.fn(() => Promise.resolve()),
		quitAndInstall: vi.fn(),
		setFeedURL: vi.fn(),
		channel: "",
		allowPrerelease: false,
		allowDowngrade: false,
		autoDownload: false,
		autoInstallOnAppQuit: false,
		disableDifferentialDownload: false,
		logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() },
		httpExecutor: { request: vi.fn(async () => null) },
		downloadedUpdateHelper: { clear: vi.fn(() => Promise.resolve()) },
	};
	autoUpdater.on.mockImplementation(() => autoUpdater);
	vi.doMock("./mac-update-progress", () => ({
		startMacUpdateProgress: vi.fn(async () => ({ assertAlive: vi.fn(), fail: vi.fn(async () => undefined) })),
	}));
	vi.doMock("../../scripts/mac-differential-rollout.json", () => ({ default: { enabled: true } }));
	vi.doMock("./mac-differential-v2-updater", () => ({
		MacDifferentialV2Updater: class { constructor() { return autoUpdater; } },
	}));
	vi.doMock("electron-updater", () => ({ autoUpdater }));
	vi.doMock("electron", () => ({
		powerMonitor: new EventEmitter(),
		autoUpdater: new EventEmitter(),
		app: { isPackaged: true, getVersion: () => "1.0.0" },
		BrowserWindow: { getAllWindows: vi.fn(() => [] as unknown[]) },
		dialog: { showMessageBox: vi.fn() },
	}));
	let persisted: UpdateSettings = { enabled: true, channel: "latest", nightlyAck: false, feature: null };
	const readUpdateSettings = vi.fn(async () => persisted);
	const writeUpdateSettings = vi.fn(async (_dir: string, next: UpdateSettings) => { persisted = next; });
	vi.doMock("./update-settings", () => ({
		readUpdateSettings,
		writeUpdateSettings,
		updateUpdateSettings: vi.fn(async (_dir: string, update: (current: UpdateSettings) => UpdateSettings | Promise<UpdateSettings>) => {
			const next = await update(persisted);
			if (next !== persisted) await writeUpdateSettings(_dir, next);
			return next;
		}),
		UPDATE_SETTINGS_FILE_NAME: "update-settings.json",
		macDifferentialUpdatesEnabled: () => false,
	}));
	vi.doMock("./feature-builds", () => ({
		reconcileFeaturePin: (current: UpdateSettings) => Promise.resolve({ settings: current, cleared: false }),
	}));
	const sent: { channel: string; payload: unknown }[] = [];
	const module = await import("./auto-updater");
	module.setRendererSink(() => ({ send: (channel: string, payload: unknown) => { sent.push({ channel, payload }); } }));
	module.__setStagingProbesForTesting({ stagingDiskIsFull: () => false });
	const statuses = () => sent.filter((m) => m.channel === "updates:status").map((m) => m.payload);
	return { module, autoUpdater, statuses };
}

function automaticCheckTimers(setIntervalSpy: { mock: { calls: unknown[][] } }): number {
	return setIntervalSpy.mock.calls.filter((call) => call[1] === AUTOMATIC_CHECK_INTERVAL_MS).length;
}

describe("fork builds turn the updater off", () => {
	it("reads AO_FORK_BUILD", async () => {
		vi.stubEnv("AO_FORK_BUILD", "1");
		const { isForkBuild } = await import("./fork-build");
		expect(isForkBuild()).toBe(true);
		vi.stubEnv("AO_FORK_BUILD", "");
		expect(isForkBuild()).toBe(false);
	});

	it("control: an upstream build checks on start and schedules periodic checks", async () => {
		const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
		const { module, autoUpdater } = await importAutoUpdater(false);

		await module.startAutoUpdates(stateDir);

		expect(autoUpdater.checkForUpdates).toHaveBeenCalledTimes(1);
		expect(automaticCheckTimers(setIntervalSpy)).toBeGreaterThan(0);
	});

	it("never checks on start, on settings changes, or on a timer", async () => {
		const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
		const { module, autoUpdater } = await importAutoUpdater(true);

		await module.startAutoUpdates(stateDir);
		await module.setUpdateSettings(stateDir, { enabled: true, channel: "nightly", nightlyAck: true, feature: null });

		expect(autoUpdater.checkForUpdates).not.toHaveBeenCalled();
		expect(autoUpdater.downloadUpdate).not.toHaveBeenCalled();
		expect(automaticCheckTimers(setIntervalSpy)).toBe(0);
	});

	it("reports updates off for a manual check, download and return home", async () => {
		const { module, autoUpdater, statuses } = await importAutoUpdater(true);

		await module.checkForUpdatesNow(stateDir, { requestId: "check" });
		await module.downloadUpdateNow("download");
		await module.returnToHome(stateDir, "home");

		expect(autoUpdater.checkForUpdates).not.toHaveBeenCalled();
		expect(autoUpdater.downloadUpdate).not.toHaveBeenCalled();
		for (const requestId of ["check", "download", "home"]) {
			expect(statuses()).toContainEqual(expect.objectContaining({
				state: "unsupported",
				message: expect.stringContaining("Updates are off in this fork build"),
				requestId,
			}));
		}
	});
});
