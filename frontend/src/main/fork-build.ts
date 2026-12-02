// forgejo: is this a fork desktop build?
//
// .github/workflows/fork-release.yml builds with AO_FORK_BUILD=1, which
// vite.main.config.ts bakes into the main bundle. A fork build updates from the
// fork's own GitHub Releases (the build bakes AO_RELEASE_REPO, the fork, into
// app-update.yml, and the release publishes the latest*.yml feeds), so the
// updater needs no change. What a fork build must not obey is upstream's
// desktop version floor: it lives in upstream's repository and would tell a
// fork build it is unsupported and send the user to upstream's downloads.

export function isForkBuild(): boolean {
	return process.env.AO_FORK_BUILD === "1";
}
