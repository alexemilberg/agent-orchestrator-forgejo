import { describe, expect, it } from "vitest";
import { compareVersions, feedFile, feedUrl, isReleaseRepo, newestRelease, type GithubRelease } from "./update-feed";

const WIN = "latest.yml";

const release = (tag: string, extra: Partial<GithubRelease> = {}): GithubRelease => ({
	tag_name: tag,
	draft: false,
	// As the release workflow marks them: a version with a pre-release part.
	prerelease: tag.replace(/^orc-v/, "").includes("-") && tag.startsWith("orc-v"),
	assets: [{ name: "orc-setup.exe" }, { name: "latest.yml" }],
	...extra,
});

describe("compareVersions", () => {
	it("orders by semver precedence", () => {
		const sorted = ["1.0.0", "0.10.0", "0.2.0", "1.0.0-rc.1", "1.0.0-beta.11", "1.0.0-beta.2", "1.0.0-alpha", "1.0.0-alpha.1"].sort(compareVersions);
		expect(sorted).toEqual(["0.2.0", "0.10.0", "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0"]);
		expect(compareVersions("0.2.0", "0.2.0")).toBe(0);
	});

	it("refuses a non-version", () => {
		expect(() => compareVersions("v1", "1.0.0")).toThrow(/not a version/);
	});
});

describe("newestRelease", () => {
	it("picks the newest orc release, ignoring the fork's own v* releases", () => {
		const releases = [release("v0.15.9-forgejo.4"), release("v9.9.9"), release("orc-v0.2.0"), release("orc-v0.3.0"), release("orc-v0.1.1")];
		expect(newestRelease(releases, "0.1.1", WIN)).toEqual({ version: "0.3.0", tag: "orc-v0.3.0" });
	});

	it("offers nothing when the app is current or newer", () => {
		expect(newestRelease([release("orc-v0.2.0")], "0.2.0", WIN)).toBeNull();
		expect(newestRelease([release("orc-v0.2.0")], "0.3.0", WIN)).toBeNull();
	});

	it("skips drafts and releases without a feed (0.1.x had none)", () => {
		const releases = [release("orc-v0.4.0", { draft: true }), release("orc-v0.3.0", { assets: [{ name: "orc-setup.exe" }] }), release("orc-v0.2.0")];
		expect(newestRelease(releases, "0.1.1", WIN)).toEqual({ version: "0.2.0", tag: "orc-v0.2.0" });
	});

	it("keeps a stable install on stable releases, a pre-release install on the newest of either", () => {
		const releases = [release("orc-v0.3.0-beta.1"), release("orc-v0.2.0")];
		expect(newestRelease(releases, "0.1.1", WIN)).toEqual({ version: "0.2.0", tag: "orc-v0.2.0" });
		expect(newestRelease(releases, "0.2.0-beta.1", WIN)).toEqual({ version: "0.3.0-beta.1", tag: "orc-v0.3.0-beta.1" });
		// A pre-release tag GitHub did not flag still counts as a pre-release.
		expect(newestRelease([release("orc-v0.3.0-rc.1", { prerelease: false })], "0.2.0", WIN)).toBeNull();
	});

	it("needs this platform's feed: a Linux build skips Windows-only releases", () => {
		const windowsOnly = release("orc-v0.3.0");
		const both = release("orc-v0.2.1", { assets: [{ name: "latest.yml" }, { name: "latest-linux.yml" }] });
		expect(newestRelease([windowsOnly, both], "0.2.0", "latest-linux.yml")).toEqual({ version: "0.2.1", tag: "orc-v0.2.1" });
		expect(newestRelease([windowsOnly, both], "0.2.0", WIN)).toEqual({ version: "0.3.0", tag: "orc-v0.3.0" });
	});

	it("ignores malformed tags", () => {
		expect(newestRelease([release("orc-vnext"), release("orc-v1.2")], "0.1.0", WIN)).toBeNull();
	});
});

describe("feed locations", () => {
	it("names each platform's feed as electron-updater does", () => {
		expect(feedFile("win32")).toBe("latest.yml");
		expect(feedFile("linux")).toBe("latest-linux.yml");
		expect(feedFile("darwin")).toBeNull();
	});

	it("validates owner/repo", () => {
		expect(isReleaseRepo("alexemilberg/agent-orchestrator-forgejo")).toBe(true);
		expect(isReleaseRepo("")).toBe(false);
		expect(isReleaseRepo("a/b/c")).toBe(false);
		expect(isReleaseRepo("https://github.com/a/b")).toBe(false);
	});

	it("points at the release's download folder", () => {
		expect(feedUrl("o/r", "orc-v0.2.0")).toBe("https://github.com/o/r/releases/download/orc-v0.2.0/");
	});
});
