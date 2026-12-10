#!/usr/bin/env node
// Builds what a packaged orc bundles beside the app (forge.config.ts lists
// it as an extra resource), before `npm run package` / `npm run make`:
// `orcd`, the daemon, a release build (rust/target/release). It also drives
// Claude Code (`orcd claude-acp`), so no Node runtime or ACP adapter is
// bundled. Run on the target OS: it is a native build. Claude Code itself is
// not bundled; the daemon drives the user's installed `claude`.

import { spawnSync } from "node:child_process";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// Electron Forge 7's packager stops silently (exit 0, no output folder) while
// unzipping Electron on Node 26; Node 22 and 24 work.
const nodeMajor = Number(process.versions.node.split(".")[0]);
if (nodeMajor > 24) {
	console.error(`Packaging needs Node 24 or older (this is ${process.version}); e.g. \`fnm use 24\`.`);
	process.exit(1);
}

const desktopDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const rustDir = resolve(desktopDir, "..");

function run(command, args, cwd) {
	console.log(`> ${command} ${args.join(" ")}`);
	const result = spawnSync(command, args, { cwd, stdio: "inherit", windowsHide: true });
	if (result.error) throw result.error;
	if (result.status !== 0) throw new Error(`${command} exited ${result.status}`);
}

run("cargo", ["build", "--release", "--locked", "-p", "orcd", "--bin", "orcd"], rustDir);
