// Keeps an installed orc up to date from its GitHub releases.
//
// - Which release: the newest orc-v<version> with a latest.yml, not GitHub's
//   "Latest" (the fork's own desktop app holds that); see update-feed.ts.
// - How: electron-updater's NsisUpdater with a generic feed pointing at that
//   release's download folder. It downloads in the background, checks the
//   installer's SHA-512 against latest.yml, and runs the NSIS installer
//   silently: when the user picks Restart to update, or else when the app
//   quits. Builds are unsigned, so there is no publisher check (latest.yml has
//   no publisherName); the feed comes only over HTTPS from the release repo.
// - Where: its download cache and the app-update.yml it insists on reading
//   live in ~/.ao/rust/updater, not the OS cache folder (CLAUDE.md).
// - When: shortly after launch, then every few hours, or on demand. Only a
//   packaged Windows build that knows its release repository updates.

import { app, net } from "electron";
import { appendFileSync, mkdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { NsisUpdater } from "electron-updater";
import { ElectronAppAdapter } from "electron-updater/out/ElectronAppAdapter";
import type { UpdatePhase, UpdateState } from "../shared/bridge";
import { feedUrl, isReleaseRepo, newestRelease, releasesUrl, type GithubRelease } from "./update-feed";

const FIRST_CHECK_MS = 15_000;
const CHECK_EVERY_MS = 4 * 60 * 60 * 1000;
const CACHE_DIR_NAME = "updater";
const LOG_LIMIT_BYTES = 1024 * 1024;

/** electron-updater's view of the app, with its files moved under `root`. */
class OrcAppAdapter extends ElectronAppAdapter {
	constructor(private readonly root: string) {
		super(app);
	}
	override get baseCachePath(): string {
		return this.root;
	}
	override get appUpdateConfigPath(): string {
		return path.join(this.root, CACHE_DIR_NAME, "app-update.yml");
	}
}

export interface UpdaterOptions {
	/** "owner/repo" the releases come from; empty disables updates. */
	repo: string;
	/** Where the updater keeps its files: `<root>/updater`. */
	root: string;
	onState: (state: UpdateState) => void;
	/** Runs before the installer starts (stop the daemon, so its files can be replaced). */
	beforeInstall: () => Promise<void>;
}

export class AppUpdater {
	private state: UpdateState;
	private readonly updater: NsisUpdater | null;
	private timer: NodeJS.Timeout | null = null;
	private checking: Promise<void> | null = null;
	private logFile: string | null = null;

	constructor(private readonly opts: UpdaterOptions) {
		const current = app.getVersion();
		const supported = app.isPackaged && process.platform === "win32" && isReleaseRepo(opts.repo);
		this.state = supported ? { current, phase: "idle" } : { current, phase: "unsupported" };
		if (!supported) {
			this.updater = null;
			return;
		}

		const adapter = new OrcAppAdapter(opts.root);
		const dir = path.dirname(adapter.appUpdateConfigPath);
		mkdirSync(dir, { recursive: true });
		this.logFile = path.join(dir, "updater.log");
		try {
			// Start over once it has grown; it only has to explain recent checks.
			if (statSync(this.logFile).size > LOG_LIMIT_BYTES) rmSync(this.logFile);
		} catch {
			// No log yet.
		}
		// The file electron-updater reads its cache folder name from. The feed
		// itself is set per check (setFeedURL), so its url here is a placeholder.
		writeFileSync(
			adapter.appUpdateConfigPath,
			`provider: generic\nurl: https://github.com/${opts.repo}/releases\nupdaterCacheDirName: ${CACHE_DIR_NAME}\n`,
		);
		const updater = new NsisUpdater(undefined, adapter);
		updater.logger = {
			info: (message?: unknown) => this.log("info", message),
			warn: (message?: unknown) => this.log("warn", message),
			error: (message?: unknown) => this.log("error", message),
		};
		updater.autoDownload = true;
		updater.autoInstallOnAppQuit = true;
		updater.on("update-available", (info) => this.set({ phase: "downloading", version: info.version, percent: 0 }));
		updater.on("download-progress", (progress) => {
			if (this.state.phase === "downloading") this.set({ phase: "downloading", version: this.state.version, percent: Math.floor(progress.percent) });
		});
		updater.on("update-downloaded", (info) => this.set({ phase: "ready", version: info.version }));
		updater.on("update-not-available", () => this.set({ phase: "idle", checkedAt: new Date().toISOString() }));
		updater.on("error", (error) => this.fail(error));
		this.updater = updater;
	}

	getState(): UpdateState {
		return this.state;
	}

	/** Checks soon after launch and then every few hours. */
	start(): void {
		if (!this.updater || this.timer) return;
		this.timer = setTimeout(() => {
			void this.check();
			this.timer = setInterval(() => void this.check(), CHECK_EVERY_MS);
		}, FIRST_CHECK_MS);
	}

	stop(): void {
		if (this.timer) clearTimeout(this.timer);
		this.timer = null;
	}

	/** One check at a time; nothing to do while an update downloads or waits to install. */
	check(): Promise<void> {
		if (!this.updater || this.state.phase === "downloading" || this.state.phase === "ready") return Promise.resolve();
		this.checking ??= this.runCheck().finally(() => {
			this.checking = null;
		});
		return this.checking;
	}

	private async runCheck(): Promise<void> {
		const updater = this.updater;
		if (!updater) return;
		this.set({ phase: "checking" });
		try {
			const response = await net.fetch(releasesUrl(this.opts.repo), {
				headers: { Accept: "application/vnd.github+json", "User-Agent": "orc-updater" },
			});
			if (!response.ok) throw new Error(`GitHub answered ${response.status} for the release list`);
			const releases = (await response.json()) as GithubRelease[];
			const next = newestRelease(Array.isArray(releases) ? releases : [], this.state.current);
			this.log("info", next ? `newer release: ${next.tag}` : "no newer orc release");
			if (!next) {
				this.set({ phase: "idle", checkedAt: new Date().toISOString() });
				return;
			}
			updater.setFeedURL({ provider: "generic", url: feedUrl(this.opts.repo, next.tag) });
			// Downloads on its own (autoDownload); the events above track it.
			await updater.checkForUpdates();
		} catch (error) {
			this.fail(error);
		}
	}

	/** Quits and installs the downloaded update, then starts the new version. */
	async install(): Promise<boolean> {
		if (!this.updater || this.state.phase !== "ready") return false;
		this.stop();
		await this.opts.beforeInstall();
		// Silent: the user already chose to update, so no installer wizard.
		this.updater.quitAndInstall(true, true);
		return true;
	}

	private fail(error: unknown): void {
		// A failed check or download leaves an already downloaded update in place.
		if (this.state.phase === "ready") return;
		const message = error instanceof Error ? error.message : String(error);
		this.set({ phase: "error", message: message.split("\n")[0] || "The update failed." });
	}

	private set(next: UpdatePhase): void {
		if (next.phase !== this.state.phase) {
			const detail = "version" in next ? ` ${next.version}` : "message" in next ? `: ${next.message}` : "";
			this.log(next.phase === "error" ? "error" : "info", `orc ${this.state.current}: ${next.phase}${detail}`);
		}
		this.state = { ...next, current: this.state.current };
		this.opts.onState(this.state);
	}

	/** Appends to `~/.ao/rust/updater/updater.log`; logging never breaks updating. */
	private log(level: string, message: unknown): void {
		if (!this.logFile) return;
		try {
			appendFileSync(this.logFile, `${new Date().toISOString()} ${level} ${String(message)}\n`);
		} catch {
			// A full disk or a locked file only loses the log line.
		}
	}
}
