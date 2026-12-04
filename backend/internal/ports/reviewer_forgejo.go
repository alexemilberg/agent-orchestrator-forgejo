package ports

// forgejo: this file is fork-only. The fixed commands a reviewer runs on a
// Forgejo PR instead of gh (cli/review_forgejo.go). Reviewer permission rules
// allow exactly these.

// ReviewPostForgejoCommand posts the review JSON on stdin to a Forgejo PR.
const ReviewPostForgejoCommand = "ao review post-forgejo"

// ReviewViewForgejoCommand prints a Forgejo PR's branches and merge base; it
// takes the PR's web URL as its only argument. Kiro, which has no gh pr view
// either, is not given it and diffs with git alone.
const ReviewViewForgejoCommand = "ao review view-forgejo"
