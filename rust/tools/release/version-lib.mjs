// Pure helpers for the Rust port's own version (no file or process access, so
// they are unit-tested directly). The version lives in four places that must
// agree: the cargo workspace's [workspace.package] version, the workspace
// crates' entries in Cargo.lock, and rust/desktop's package.json and
// package-lock.json. Releases are tagged orc-v<version>, a namespace apart
// from the fork's v<version> desktop releases.

export const TAG_PREFIX = "orc-v";

// Semver 2.0 without build metadata (a `+` does not belong in a git tag).
const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*))?$/;

export function isVersion(value) {
	return SEMVER.test(value);
}

/** A version with a pre-release part (1.2.0-beta.1) ships as a GitHub pre-release. */
export function isPrerelease(version) {
	return version.includes("-");
}

export function tagFor(version) {
	return `${TAG_PREFIX}${version}`;
}

/** The version a release tag names, or null when the tag is not an orc release. */
export function versionFromTag(tag) {
	const ref = tag.replace(/^refs\/tags\//, "");
	if (!ref.startsWith(TAG_PREFIX)) return null;
	const version = ref.slice(TAG_PREFIX.length);
	return isVersion(version) ? version : null;
}

/** The [workspace.package] table's body: from its header to the next table. */
function workspacePackageSpan(cargoToml) {
	const header = /^\[workspace\.package\][^\S\r\n]*\r?$/m.exec(cargoToml);
	if (!header) throw new Error("Cargo.toml has no [workspace.package] table");
	const start = header.index + header[0].length;
	const next = /^\[/m.exec(cargoToml.slice(start));
	return { start, end: next ? start + next.index : cargoToml.length };
}

const VERSION_LINE = /^(version\s*=\s*")([^"]*)(")/m;

export function readCargoVersion(cargoToml) {
	const { start, end } = workspacePackageSpan(cargoToml);
	const match = VERSION_LINE.exec(cargoToml.slice(start, end));
	if (!match) throw new Error("Cargo.toml's [workspace.package] has no version");
	return match[2];
}

export function setCargoVersion(cargoToml, version) {
	const { start, end } = workspacePackageSpan(cargoToml);
	const body = cargoToml.slice(start, end);
	if (!VERSION_LINE.test(body)) throw new Error("Cargo.toml's [workspace.package] has no version");
	return cargoToml.slice(0, start) + body.replace(VERSION_LINE, `$1${version}$3`) + cargoToml.slice(end);
}

/**
 * Cargo.lock's [[package]] entries for the given crates. Workspace crates are
 * the ones without a `source` (registry and git packages always have one).
 */
function lockPackages(cargoLock) {
	const blocks = [];
	const re = /^\[\[package\]\]\r?\n/gm;
	const starts = [];
	for (let m = re.exec(cargoLock); m; m = re.exec(cargoLock)) starts.push(m.index);
	starts.forEach((start, i) => {
		const end = i + 1 < starts.length ? starts[i + 1] : cargoLock.length;
		const text = cargoLock.slice(start, end);
		const name = /^name = "([^"]+)"/m.exec(text)?.[1];
		const version = /^version = "([^"]+)"/m.exec(text)?.[1];
		const local = !/^source = /m.test(text);
		blocks.push({ start, end, text, name, version, local });
	});
	return blocks;
}

/** name → version for the workspace's own crates in Cargo.lock. */
export function readLockVersions(cargoLock) {
	return Object.fromEntries(lockPackages(cargoLock).filter((b) => b.local).map((b) => [b.name, b.version]));
}

export function setLockVersions(cargoLock, version) {
	let out = "";
	let cursor = 0;
	for (const block of lockPackages(cargoLock)) {
		if (!block.local) continue;
		out += cargoLock.slice(cursor, block.start);
		out += block.text.replace(/^(version = ")[^"]*(")/m, `$1${version}$2`);
		cursor = block.end;
	}
	return out + cargoLock.slice(cursor);
}

/** package.json and package-lock.json carry the version at the top and on the root package. */
export function readNpmVersions(packageJson, packageLock) {
	const pkg = JSON.parse(packageJson);
	const lock = JSON.parse(packageLock);
	return { packageJson: pkg.version, packageLock: lock.version, packageLockRoot: lock.packages?.[""]?.version };
}

// Rewrites only the version values, so the files keep their formatting.
function replaceJsonVersion(text, version, occurrences) {
	let seen = 0;
	const out = text.replace(/^(\t+|\s+)"version": "[^"]*"/gm, (line, indent) => {
		seen += 1;
		return seen <= occurrences ? `${indent}"version": "${version}"` : line;
	});
	if (seen < occurrences) throw new Error(`expected ${occurrences} version fields, found ${seen}`);
	return out;
}

export function setPackageJsonVersion(packageJson, version) {
	const out = replaceJsonVersion(packageJson, version, 1);
	if (JSON.parse(out).version !== version) throw new Error("package.json: the first version field is not the package's");
	return out;
}

export function setPackageLockVersion(packageLock, version) {
	// The top-level "version", then packages[""]'s, come first in npm's layout.
	const out = replaceJsonVersion(packageLock, version, 2);
	const lock = JSON.parse(out);
	if (lock.version !== version || lock.packages?.[""]?.version !== version) {
		throw new Error("package-lock.json: unexpected layout, the root versions did not change");
	}
	return out;
}

/**
 * Every place the version lives and what it says there. `problems` is empty
 * when they all agree with the cargo workspace version.
 */
export function checkVersions(files) {
	const version = readCargoVersion(files.cargoToml);
	const problems = [];
	if (!isVersion(version)) problems.push(`Cargo.toml version ${JSON.stringify(version)} is not a semver version`);
	const lock = readLockVersions(files.cargoLock);
	if (Object.keys(lock).length === 0) problems.push("Cargo.lock lists no workspace crates");
	for (const [name, v] of Object.entries(lock)) {
		if (v !== version) problems.push(`Cargo.lock: ${name} is ${v}, expected ${version} (run cargo build, or the set command)`);
	}
	const npm = readNpmVersions(files.packageJson, files.packageLock);
	if (npm.packageJson !== version) problems.push(`desktop/package.json is ${npm.packageJson}, expected ${version}`);
	if (npm.packageLock !== version) problems.push(`desktop/package-lock.json is ${npm.packageLock}, expected ${version}`);
	if (npm.packageLockRoot !== version) {
		problems.push(`desktop/package-lock.json packages[""] is ${npm.packageLockRoot}, expected ${version}`);
	}
	return { version, problems };
}

export function setVersions(files, version) {
	if (!isVersion(version)) throw new Error(`${JSON.stringify(version)} is not a semver version (e.g. 0.2.0 or 0.2.0-beta.1)`);
	return {
		cargoToml: setCargoVersion(files.cargoToml, version),
		cargoLock: setLockVersions(files.cargoLock, version),
		packageJson: setPackageJsonVersion(files.packageJson, version),
		packageLock: setPackageLockVersion(files.packageLock, version),
	};
}
