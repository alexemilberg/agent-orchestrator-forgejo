#!/usr/bin/env node
// Regenerates the database flow page: every write the Rust daemon makes to
// its database through one chat's life, recorded from a real run.
//
//   node rust/tools/db-flow/run.mjs [--out <file>] [--json <file>] [--skip-build] [--keep]
//
// Builds `orcd` and `fake-acp-agent` (cargo build -p orcd), records the
// scenario in a throwaway home (record.mjs), writes the page (template.html)
// and checks that every moment renders. Default output:
// rust/target/db-flow/database-flow.html. Needs Node 24+ (node:sqlite), git
// and cargo. Costs no tokens: the agent is the fake one.

import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { checkPage, buildPage, readTemplate } from "./page.mjs";
import { record, STEP_IDS } from "./record.mjs";

// node:sqlite is still flagged experimental on some Node versions; the warning is noise here.
process.removeAllListeners("warning");

const here = dirname(fileURLToPath(import.meta.url));
const rustDir = resolve(here, "..", "..");
const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const option = (name, fallback) => {
	const i = args.indexOf(name);
	return i >= 0 && args[i + 1] ? resolve(args[i + 1]) : fallback;
};
if (flag("--help") || flag("-h")) {
	console.log("node rust/tools/db-flow/run.mjs [--out <file>] [--json <file>] [--skip-build] [--keep]");
	process.exit(0);
}
const out = option("--out", join(rustDir, "target", "db-flow", "database-flow.html"));
const jsonOut = option("--json", undefined);

if (!flag("--skip-build")) {
	console.log("building orcd and fake-acp-agent…");
	execFileSync("cargo", ["build", "-p", "orcd"], { cwd: rustDir, stdio: "inherit" });
}

const { base, steps } = await record({
	bin: join(rustDir, "target", "debug"),
	keep: flag("--keep"),
	log: (line) => console.log(line),
});
if (flag("--keep")) console.log(`kept the run's home and repository in ${base}`);
if (jsonOut) {
	mkdirSync(dirname(jsonOut), { recursive: true });
	writeFileSync(jsonOut, JSON.stringify({ base, steps }, null, 1));
	console.log(`wrote ${jsonOut}`);
}

const html = buildPage({ template: readTemplate(join(here, "template.html")), base, steps });
const { moments, problems } = checkPage(html, STEP_IDS);
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, html);
console.log(`wrote ${out} (${moments} moments, ${Math.round(html.length / 1024)} KB)`);
if (problems.length) {
	console.error(`the page has problems:\n- ${problems.join("\n- ")}`);
	process.exit(1);
}
