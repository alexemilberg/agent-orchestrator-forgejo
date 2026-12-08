#!/usr/bin/env node
// Builds what a packaged orc bundles beside the app (forge.config.ts lists
// them as extra resources), before `npm run package` / `npm run make`:
//
// - `aors`: the daemon, a release build (rust/target/release).
// - `acp-runtime`: a pinned Node plus the patched `claude-agent-acp` adapter,
//   built by scripts/build-acp-runtime.mjs from acp-runtime/ into
//   resources/acp-runtime (both taken over from the old Electron app). It is
//   cached: a second run with the same inputs does nothing.
//
// Run on the target OS: both are native builds. Claude Code itself is not
// bundled; the daemon drives the user's installed `claude`.

import { spawnSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

// Electron Forge 7's packager stops silently (exit 0, no output folder) while
// unzipping Electron on Node 26; Node 22 and 24 work.
const nodeMajor = Number(process.versions.node.split(".")[0]);
if (nodeMajor > 24) {
	console.error(`Packaging needs Node 24 or older (this is ${process.version}); e.g. \`fnm use 24\`.`);
	process.exit(1);
}

const rustDir = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

function run(command, args, cwd) {
	console.log(`> ${command} ${args.join(" ")}`);
	const result = spawnSync(command, args, { cwd, stdio: "inherit", windowsHide: true });
	if (result.error) throw result.error;
	if (result.status !== 0) throw new Error(`${command} exited ${result.status}`);
}

run("cargo", ["build", "--release", "--locked", "-p", "aors", "--bin", "aors"], rustDir);
const desktopDir = join(rustDir, "desktop");
run(process.execPath, [join(desktopDir, "scripts", "build-acp-runtime.mjs")], desktopDir);
