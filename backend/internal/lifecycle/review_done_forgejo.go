package lifecycle

// forgejo: this file is fork-only.

// isForgejoReviewSummary reports whether an observed review summary id is the
// Forgejo review the reviewer posted. The Forgejo adapter records a review's
// summary as "review:<id>" (adapters/scm/forgejo/observer_provider.go), while
// `ao review post-forgejo` prints the bare id the run records. Its inline
// comments carry the bare id, so they need no mapping.
func isForgejoReviewSummary(summaryID, reviewID string) bool {
	return reviewID != "" && summaryID == "review:"+reviewID
}
