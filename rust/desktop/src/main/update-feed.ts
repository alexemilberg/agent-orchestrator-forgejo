// Pure helpers for orc's updater (src/main/updater.ts): which GitHub release
// to update to. No Electron, no network, so they are unit-tested directly.
//
// orc's releases share the repository with the fork's own desktop releases,
// which own GitHub's "Latest" badge, so the stock GitHub provider would offer
// the wrong app. Instead the updater lists the releases, keeps orc's (tagged
// orc-v<version>, see rust/tools/release), and points electron-updater's
// generic provider at the chosen release's download folder, where the release
// workflow publishes the feeds: latest.yml (Windows) and latest-linux.yml
// (Linux), as electron-updater names them.

export const TAG_PREFIX = "orc-v";

/** The feed electron-updater reads on `platform`, or null where orc has none. */
export function feedFile(platform: NodeJS.Platform): string | null {
	if (platform === "win32") return "latest.yml";
	if (platform === "linux") return "latest-linux.yml";
	return null;
}

/** The fields of GitHub's release JSON the updater reads. */
export interface GithubRelease {
	tag_name: string;
	draft: boolean;
	prerelease: boolean;
	assets?: { name: string }[];
}

interface Parsed {
	core: [number, number, number];
	pre: string[];
}

const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/;

function parse(version: string): Parsed | null {
	const m = SEMVER.exec(version);
	if (!m) return null;
	return { core: [Number(m[1]), Number(m[2]), Number(m[3])], pre: m[4] ? m[4].split(".") : [] };
}

export function isVersion(version: string): boolean {
	return parse(version) !== null;
}

export function isPrerelease(version: string): boolean {
	return (parse(version)?.pre.length ?? 0) > 0;
}

/** Semver precedence: negative when a < b, 0 when equal, positive when a > b. Throws on a non-version. */
export function compareVersions(a: string, b: string): number {
	const pa = parse(a);
	const pb = parse(b);
	if (!pa || !pb) throw new Error(`not a version: ${pa ? b : a}`);
	for (let i = 0; i < 3; i++) {
		if (pa.core[i] !== pb.core[i]) return pa.core[i] - pb.core[i];
	}
	// A release outranks its pre-releases.
	if (!pa.pre.length || !pb.pre.length) return (pa.pre.length ? -1 : 0) + (pb.pre.length ? 1 : 0);
	for (let i = 0; i < Math.min(pa.pre.length, pb.pre.length); i++) {
		const x = pa.pre[i];
		const y = pb.pre[i];
		if (x === y) continue;
		const nx = /^\d+$/.test(x);
		const ny = /^\d+$/.test(y);
		if (nx && ny) return Number(x) - Number(y);
		if (nx !== ny) return nx ? -1 : 1;
		return x < y ? -1 : 1;
	}
	return pa.pre.length - pb.pre.length;
}

/**
 * The newest orc release that is newer than `current` and has `feed` (this
 * platform's feed file), or null. Drafts never count; pre-releases only for a pre-release build (as
 * electron-updater's own default), so a stable install stays stable.
 */
export function newestRelease(releases: GithubRelease[], current: string, feed: string): { version: string; tag: string } | null {
	const allowPrerelease = isPrerelease(current);
	let best: { version: string; tag: string } | null = null;
	for (const release of releases) {
		if (release.draft || (release.prerelease && !allowPrerelease)) continue;
		if (!release.tag_name.startsWith(TAG_PREFIX)) continue;
		const version = release.tag_name.slice(TAG_PREFIX.length);
		if (!isVersion(version)) continue;
		if (!allowPrerelease && isPrerelease(version)) continue;
		if (!release.assets?.some((asset) => asset.name === feed)) continue;
		if (compareVersions(version, current) <= 0) continue;
		if (!best || compareVersions(version, best.version) > 0) best = { version, tag: release.tag_name };
	}
	return best;
}

/** "owner/repo", as GitHub names a repository. */
export function isReleaseRepo(value: string): boolean {
	return /^[A-Za-z0-9-]+\/[A-Za-z0-9._-]+$/.test(value);
}

export function releasesUrl(repo: string): string {
	return `https://api.github.com/repos/${repo}/releases?per_page=50`;
}

/** The release's download folder: electron-updater reads the feed from it and fetches the installer beside it. */
export function feedUrl(repo: string, tag: string): string {
	return `https://github.com/${repo}/releases/download/${encodeURIComponent(tag)}/`;
}
