#!/usr/bin/env node
// Builds what a packaged orc bundles beside the app (forge.config.ts lists
// them as extra resources), before `npm run package` / `npm run make`:
//
// - `aors`: the daemon, a release build (rust/target/release).
// - `.package/acp-runtime`: the patched `claude-agent-acp` adapter. It is
//   built by scripts/build-acp-runtime.mjs from acp-runtime/ into
//   resources/acp-runtime (both taken over from the old Electron app; cached,
//   a second run with the same inputs does nothing), then copied here without
//   that runtime's own Node: orc runs the adapter on its built-in Node instead
//   (daemonExtraEnv in src/main/daemon-protocol.ts).
//
// Run on the target OS: both are native builds. Claude Code itself is not
// bundled; the daemon drives the user's installed `claude`.

import { spawnSync } from "node:child_process";
import { cpSync, existsSync, rmSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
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

run("cargo", ["build", "--release", "--locked", "-p", "aors", "--bin", "aors"], rustDir);
run(process.execPath, [join(desktopDir, "scripts", "build-acp-runtime.mjs")], desktopDir);

const built = join(desktopDir, "resources", "acp-runtime");
const staged = join(desktopDir, ".package", "acp-runtime");
rmSync(staged, { recursive: true, force: true });
cpSync(built, staged, {
	recursive: true,
	// The runtime's top-level node/ folder is the Node orc does not need.
	filter: (source) => {
		const rel = relative(built, source);
		return rel !== "node" && !rel.startsWith(`node${sep}`);
	},
});
const adapter = join(staged, "node_modules", "@agentclientprotocol", "claude-agent-acp", "dist", "index.js");
if (!existsSync(adapter)) throw new Error(`the staged ACP runtime has no adapter (${adapter})`);
console.log(`Staged the ACP runtime (without Node) in ${staged}`);
