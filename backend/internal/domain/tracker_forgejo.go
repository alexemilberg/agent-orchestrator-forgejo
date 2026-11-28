package domain

// forgejo: this file is fork-only.

// TrackerProviderForgejo is the Forgejo/Gitea issue tracker. Its TrackerID
// and TrackerRepo always carry Host: the instance's configured authority
// (ForgejoHost.Authority), as there is no default instance. Origins on a
// listed Forgejo host infer it (InferTrackerProvider).
const TrackerProviderForgejo TrackerProvider = ForgejoProvider
