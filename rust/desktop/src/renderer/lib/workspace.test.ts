import { describe, expect, it } from "vitest";
import type { SessionView } from "../../shared/bridge";
import { worktreeOutcome } from "./workspace";

function session(over: Partial<SessionView> = {}): SessionView {
	return {
		id: "app-1",
		projectId: "app",
		displayName: "",
		mode: "chat",
		harness: "claude-code",
		status: "terminated",
		displayStatus: "Terminated",
		activity: { state: "exited", lastActivityAt: "" },
		isTerminated: true,
		createdAt: "",
		updatedAt: "",
		branch: "orchestrator/app-1",
		workspace: { kind: "worktree", path: "/wt/app-1", state: "removed" },
		...over,
	};
}

describe("worktreeOutcome", () => {
	it("says when the folder was removed", () => {
		expect(worktreeOutcome(session())).toEqual({ message: "The worktree was removed." });
	});

	it("says when the branch was kept", () => {
		expect(worktreeOutcome(session({ workspace: { kind: "worktree", state: "removed", note: "The branch was kept" } }))).toEqual({
			message: "The worktree was removed. The branch was kept.",
		});
	});

	it("offers the folder when uncommitted changes kept it", () => {
		expect(worktreeOutcome(session({ workspace: { kind: "worktree", path: "/wt/app-1", state: "kept", note: "uncommitted changes" } }))).toEqual({
			message: "The worktree was kept because it has uncommitted changes.",
			folder: "/wt/app-1",
		});
	});

	it("says nothing for a live chat or one that used the project folder", () => {
		expect(worktreeOutcome(session({ isTerminated: false, status: "idle" }))).toBeNull();
		expect(worktreeOutcome(session({ workspace: { kind: "project", path: "/repo", state: "ready" } }))).toBeNull();
	});
});
