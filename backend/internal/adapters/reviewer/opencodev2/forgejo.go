package opencodev2

// forgejo: this file is fork-only. A reviewer on a Forgejo PR runs two fixed
// AO commands instead of gh (cli/review_forgejo.go): post-forgejo reads the
// review JSON from stdin and takes no arguments; view-forgejo takes the PR's
// URL and only reads.

import "github.com/aoagents/agent-orchestrator/backend/internal/ports"

var forgejoShellAllow = []string{
	ports.ReviewPostForgejoCommand,
	ports.ReviewViewForgejoCommand + " *",
}

// forgejoShellDeny keeps shell syntax out of the view-forgejo argument, as
// the deny rules in reviewerPermissions do for gh api and git. Later rules
// win, so these are appended after the allows.
var forgejoShellDeny = []string{
	ports.ReviewViewForgejoCommand + " *>*",
	ports.ReviewViewForgejoCommand + " *<*",
	ports.ReviewViewForgejoCommand + " *|*",
	ports.ReviewViewForgejoCommand + " *;*",
	ports.ReviewViewForgejoCommand + " *&*",
	ports.ReviewViewForgejoCommand + " *`*",
	ports.ReviewViewForgejoCommand + " *$(*",
}

func appendForgejoShellRules(rules []permissionRule, resources []string, effect string) []permissionRule {
	for _, resource := range resources {
		rules = append(rules, permissionRule{Action: "shell", Resource: resource, Effect: effect})
	}
	return rules
}
