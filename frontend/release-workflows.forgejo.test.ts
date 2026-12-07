// forgejo: fork-release.yml is the one workflow allowed to publish a release
// (release-workflows.test.ts exempts it by name). Pin it to that narrow shape:
// a manual run or a passed CI run for a push to this repository's main, write
// access only in the release job, create-only, a fork build whose updater
// follows this repository's feeds, and no upstream Sentry.
import { readFile } from "node:fs/promises";
import path from "node:path";
import { describe, expect, it } from "vitest";

const workflowPath = path.resolve(import.meta.dirname, "..", ".github", "workflows-archive", "fork-release.yml"); // forgejo: archived old CI (FORK.md)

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
	it("runs by hand or after CI on main, plus a no-release build on pull requests", async () => {
		const workflow = await readWorkflow();
		const triggers = workflow.slice(workflow.indexOf("\non:\n"), workflow.indexOf("\npermissions:\n"));
		expect(triggers).toMatch(/^ {2}workflow_dispatch:$/m);
		expect(triggers).toMatch(/^ {2}pull_request:$/m);
		expect(triggers).toMatch(/^ {2}workflow_run:\n {4}workflows: \[CI\]\n {4}types: \[completed\]\n {4}branches: \[main\]$/m);
		expect(triggers).not.toMatch(/^ {2}(push|schedule|pull_request_target|release):/m);
	});

	it("releases automatically only after CI passed for a push to this repository's main", async () => {
		const prepare = jobBlock(await readWorkflow(), "prepare");
		for (const condition of [
			"github.event.workflow_run.conclusion == 'success'",
			"github.event.workflow_run.event == 'push'",
			"github.event.workflow_run.head_branch == 'main'",
			"github.event.workflow_run.head_repository.full_name == github.repository",
		]) {
			expect(prepare).toContain(condition);
		}
		expect(prepare).toContain("ref: ${{ inputs.ref || github.event.workflow_run.head_sha ||");
	});

	it("grants write access only to the release job, which needs a manual run or CI on main", async () => {
		const workflow = await readWorkflow();
		expect(workflow).toMatch(/^permissions:\n {2}contents: read$/m);
		expect(workflow.match(/contents: write/g)).toHaveLength(1);
		const release = jobBlock(workflow, "release");
		expect(release).toMatch(
			/^ {4}if: github\.event_name == 'workflow_dispatch' \|\| github\.event_name == 'workflow_run'$/m,
		);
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
