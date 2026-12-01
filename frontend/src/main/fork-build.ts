// forgejo: fork desktop builds turn the in-app updater off.
//
// .github/workflows/fork-release.yml builds with AO_FORK_BUILD=1, which
// vite.main.config.ts bakes into the main bundle. Those builds are unsigned and
// ship no update feed (upstream's private release conductor writes the
// latest*.yml feeds), and the baked feed would otherwise follow upstream's
// releases and replace the fork with an upstream build. So a fork build never
// checks for, downloads or installs updates: new versions are installed by hand
// from the fork's GitHub Releases page.

export function isForkBuild(): boolean {
	return process.env.AO_FORK_BUILD === "1";
}

export const FORK_UPDATES_OFF_MESSAGE =
	"Updates are off in this fork build. Install new versions from the fork's GitHub Releases page.";
