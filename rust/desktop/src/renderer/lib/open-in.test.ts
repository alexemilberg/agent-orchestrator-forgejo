import { describe, expect, it } from "vitest";
import type { SessionView } from "../../shared/bridge";
import { preferredTarget, validateOpenInRequest, type OpenTarget } from "../../shared/open-in";
import { spawnSpec } from "../../main/launch-command";
import { openInGroups, worktreeUnavailable } from "./open-in";

const code: OpenTarget = { id: "vscode", name: "VS Code", kind: "editor" };
const zed: OpenTarget = { id: "zed", name: "Zed", kind: "editor" };
const files: OpenTarget = { id: "file-manager", name: "File Explorer", kind: "file_manager" };
const wt: OpenTarget = { id: "windows-terminal", name: "Windows Terminal", kind: "terminal" };

function session(workspace: SessionView["workspace"], workspacePath?: string): SessionView {
	return { id: "s1", workspace, workspacePath } as SessionView;
}

describe("open in", () => {
	it("defaults to the remembered app, else the first editor, else the file manager", () => {
		expect(preferredTarget({ targets: [code, zed, files], preferredId: "zed", terminalId: null })).toBe(zed);
		expect(preferredTarget({ targets: [code, zed, files], preferredId: "cursor", terminalId: null })).toBe(code);
		expect(preferredTarget({ targets: [files, wt], preferredId: null, terminalId: null })).toBe(files);
		expect(preferredTarget(null)).toBeUndefined();
	});

	it("groups editors, the file manager and terminals in that order", () => {
		expect(openInGroups([wt, code, files, zed])).toEqual([[code, zed], [files], [wt]]);
		expect(openInGroups([files])).toEqual([[files]]);
	});

	it("says why a chat's worktree cannot open", () => {
		expect(worktreeUnavailable(session({ kind: "worktree", state: "ready", path: "/t" }))).toBeNull();
		expect(worktreeUnavailable(session(undefined, "/t"))).toBeNull();
		expect(worktreeUnavailable(session({ kind: "worktree", state: "kept", path: "/t" }))).toBeNull();
		expect(worktreeUnavailable(session({ kind: "worktree", state: "removed" }))).toMatch(/removed/);
		expect(worktreeUnavailable(session({ kind: "worktree", state: "preparing" }))).toMatch(/prepared/);
		expect(worktreeUnavailable(session(undefined))).toMatch(/no worktree/);
	});

	it("accepts only a qualified session id and a plain target id from the renderer", () => {
		expect(validateOpenInRequest({ sessionId: "local:proj-12" })).toEqual({ ok: true, sessionId: "local:proj-12" });
		expect(validateOpenInRequest({ sessionId: "local:proj-12", targetId: "vscode" })).toEqual({ ok: true, sessionId: "local:proj-12", targetId: "vscode" });
		expect(validateOpenInRequest({ sessionId: "proj-12" }).ok).toBe(false);
		expect(validateOpenInRequest({ sessionId: "local:../x" }).ok).toBe(false);
		expect(validateOpenInRequest({ sessionId: "../x" }).ok).toBe(false);
		expect(validateOpenInRequest({ sessionId: "s", targetId: "C:\\evil.exe" }).ok).toBe(false);
		expect(validateOpenInRequest(null).ok).toBe(false);
	});

	it("runs a .cmd shim through cmd.exe with delayed expansion off", () => {
		const spec = spawnSpec("C:\\bin\\code.cmd", ["D:\\tree"], "win32", { ComSpec: "C:\\Windows\\system32\\cmd.exe" });
		expect(spec.command).toBe("C:\\Windows\\system32\\cmd.exe");
		expect(spec.args).toEqual(["/d", "/s", "/v:off", "/c", '""C:\\bin\\code.cmd" "D:\\tree""']);
		expect(spec.viaCmd).toBe(true);
		expect(spawnSpec("C:\\bin\\Code.exe", ["D:\\tree"], "win32", {})).toEqual({ command: "C:\\bin\\Code.exe", args: ["D:\\tree"] });
	});
});
