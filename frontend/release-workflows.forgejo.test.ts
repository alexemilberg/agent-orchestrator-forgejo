// forgejo: fork-release.yml is the one workflow allowed to publish a release
// (release-workflows.test.ts exempts it by name). Pin it to that narrow shape:
// a manual run only, write access only in the release job, create-only, a
// fork build whose updater follows this repository's feeds, and no upstream
// Sentry.
import { readFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it } from "vitest";

const workflowPath = path.resolve(import.meta.dirname, "..", ".github", "workflows", "fork-release.yml");

async function readWorkflow(): Promise<string> {
	return (await readFile(workflowPath, "utf8")).replace(/\r\n/g, "\n");
}

// The text of one top-level job: from "  <name>:" to the next job or the end.
function jobBlock(workflow: string, name: string): string {
	const jobs = workflow.slice(workflow.indexOf("\njobs:\n"));
	const start = jobs.search(new RegExp(`^  ${name}:\\n`, "m"));
	expect(start, `job ${name}`).toBeGreaterThanOrEqual(0);
	const block = jobs.slice(start);
	const afterHeader = block.indexOf("\n") + 1;
	const next = block.slice(afterHeader).search(/^  [\w-]+:\n/m);
	return next < 0 ? block : block.slice(0, afterHeader + next);
}

describe("fork release workflow", () => {
	it("runs only by hand, plus a no-release build on pull requests", async () => {
		const workflow = await readWorkflow();
		const triggers = workflow.slice(workflow.indexOf("\non:\n"), workflow.indexOf("\npermissions:\n"));
		expect(triggers).toMatch(/^ {2}workflow_dispatch:$/m);
		expect(triggers).toMatch(/^ {2}pull_request:$/m);
		expect(triggers).not.toMatch(/^ {2}(push|schedule|pull_request_target|release|workflow_run):/m);
	});

	it("grants write access only to the release job, which needs a manual run", async () => {
		const workflow = await readWorkflow();
		expect(workflow).toMatch(/^permissions:\n {2}contents: read$/m);
		expect(workflow.match(/contents: write/g)).toHaveLength(1);
		const release = jobBlock(workflow, "release");
		expect(release).toMatch(/^ {4}if: github\.event_name == 'workflow_dispatch'$/m);
		expect(release).toMatch(/^ {6}contents: write$/m);
	});

	it("only creates releases", async () => {
		const workflow = await readWorkflow();
		expect(workflow).toMatch(/gh release create\b/);
		expect(workflow).not.toMatch(/gh release (?:delete|edit|upload)\b/);
		expect(workflow).not.toMatch(/git push\b|git tag\b|electron-forge publish|npm run publish/);
		expect(workflow).not.toMatch(/(?:--method|-X)\s+(?:DELETE|PATCH|POST|PUT)/);
	});

	it("builds a fork build that updates from this repository, without upstream's Sentry", async () => {
		const build = jobBlock(await readWorkflow(), "build");
		expect(build).toMatch(/^ {10}AO_FORK_BUILD: "1"$/m);
		expect(build).toMatch(/^ {10}AO_RELEASE_REPO: \$\{\{ github\.repository \}\}$/m);
		expect(build).not.toMatch(/AO_PUBLISHED_BUILD:/);
	});

	it("publishes the update feeds the installed apps read", async () => {
		const workflow = await readWorkflow();
		expect(jobBlock(workflow, "feeds")).toMatch(/node frontend\/scripts\/feed\.mjs "\$PWD\/dist" "\$VERSION" latest$/m);
		const release = jobBlock(workflow, "release");
		expect(release).toMatch(/^ {10}name: release-assets$/m);
		expect(release).toMatch(/gh release create "\$TAG" dist\/\*/);
	});
});
