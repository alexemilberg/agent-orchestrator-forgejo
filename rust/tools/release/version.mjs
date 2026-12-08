#!/usr/bin/env node
// The Rust port's own version, separate from the fork's desktop app version.
//
//   node rust/tools/release/version.mjs                 print the version
//   node rust/tools/release/version.mjs check [--tag orc-vX.Y.Z] [--github-output]
//   node rust/tools/release/version.mjs set <X.Y.Z[-pre]>
//
// `check` fails unless rust/Cargo.toml, rust/Cargo.lock and rust/desktop's
// package.json and package-lock.json all carry the same version, and (with
// --tag) the tag names it. --github-output also writes version, tag and
// prerelease to $GITHUB_OUTPUT for the release workflow. `set` rewrites all
// four; commit them and merge to main to release (see rust/README.md).

import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { checkVersions, isPrerelease, setVersions, tagFor, versionFromTag } from "./version-lib.mjs";

const rustDir = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const paths = {
	cargoToml: join(rustDir, "Cargo.toml"),
	cargoLock: join(rustDir, "Cargo.lock"),
	packageJson: join(rustDir, "desktop", "package.json"),
	packageLock: join(rustDir, "desktop", "package-lock.json"),
};
const read = () => Object.fromEntries(Object.entries(paths).map(([key, file]) => [key, readFileSync(file, "utf8")]));

function fail(message) {
	console.error(`version: ${message}`);
	process.exit(1);
}

const [command = "print", ...rest] = process.argv.slice(2);
const option = (name) => {
	const i = rest.indexOf(name);
	return i >= 0 ? rest[i + 1] : undefined;
};

if (command === "set") {
	const version = rest[0];
	if (!version) fail("usage: version.mjs set <version>");
	let next;
	try {
		next = setVersions(read(), version);
	} catch (error) {
		fail(error.message);
	}
	for (const [key, text] of Object.entries(next)) writeFileSync(paths[key], text);
	const { problems } = checkVersions(read());
	if (problems.length) fail(`after set:\n  ${problems.join("\n  ")}`);
	console.log(`Set the Rust port to ${version} (release tag ${tagFor(version)}).`);
} else if (command === "check" || command === "print") {
	const { version, problems } = checkVersions(read());
	if (problems.length) fail(`the version is not consistent:\n  ${problems.join("\n  ")}`);
	const tag = option("--tag");
	if (tag !== undefined) {
		const tagged = versionFromTag(tag);
		if (tagged === null) fail(`${tag} is not a release tag (expected ${tagFor("<version>")})`);
		if (tagged !== version) fail(`tag ${tag} names ${tagged}, but the code says ${version}`);
	}
	if (rest.includes("--github-output")) {
		const out = process.env.GITHUB_OUTPUT;
		if (!out) fail("--github-output needs GITHUB_OUTPUT");
		appendFileSync(out, `version=${version}\ntag=${tagFor(version)}\nprerelease=${isPrerelease(version)}\n`);
	}
	console.log(command === "print" ? version : `${version} (tag ${tagFor(version)}): consistent`);
} else {
	fail(`unknown command ${command}; use print, check or set`);
}
