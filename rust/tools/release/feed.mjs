#!/usr/bin/env node
// Writes the feed orc's in-app updater reads (electron-updater's format; see
// rust/desktop/src/main/updater.ts) beside a release's installer:
//
//   node rust/tools/release/feed.mjs <installer> <version>
//
// latest.yml for the Windows installer (.exe), latest-linux.yml for the Linux
// AppImage (.AppImage): electron-updater's names for each platform's feed. The
// updater fetches it from the release's download folder, downloads the file
// named in it and checks that file's SHA-512 against it.

import { createHash } from "node:crypto";
import { readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** The feed's file name for an installer, by its extension. */
export function feedName(file) {
	if (file.endsWith(".exe")) return "latest.yml";
	if (file.endsWith(".AppImage")) return "latest-linux.yml";
	throw new Error(`no feed for ${JSON.stringify(file)}: expected a .exe or .AppImage`);
}

/** The feed for one installer. `sha512` is base64, as electron-updater expects. */
export function buildFeed({ version, file, sha512, size, releaseDate }) {
	if (!/^[\w.-]+$/.test(file)) throw new Error(`unexpected installer name ${JSON.stringify(file)}`);
	return [
		`version: ${version}`,
		"files:",
		`  - url: ${file}`,
		`    sha512: ${sha512}`,
		`    size: ${size}`,
		`path: ${file}`,
		`sha512: ${sha512}`,
		`releaseDate: '${releaseDate}'`,
		"",
	].join("\n");
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
	const [installer, version] = process.argv.slice(2);
	if (!installer || !version) {
		console.error("usage: feed.mjs <installer.exe|installer.AppImage> <version>");
		process.exit(1);
	}
	const file = basename(installer);
	if (!file.includes(version)) {
		console.error(`feed: ${file} does not carry version ${version}`);
		process.exit(1);
	}
	const sha512 = createHash("sha512").update(readFileSync(installer)).digest("base64");
	const feed = buildFeed({ version, file, sha512, size: statSync(installer).size, releaseDate: new Date().toISOString() });
	const out = join(dirname(installer), feedName(file));
	writeFileSync(out, feed);
	console.log(`Wrote ${out}:\n${feed}`);
}
