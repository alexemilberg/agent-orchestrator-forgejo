import { describe, expect, it } from "vitest";
import type { FileEdit } from "../../shared/bridge";
import { diffEdits } from "./diffed-edit";

const edit = (activityId: string, newText: string): FileEdit => ({ activityId, at: "", status: "modified", oldText: "let a;\n", newText });

describe("diffEdits", () => {
	it("keeps the diffs of edits that did not change when the list loads again", () => {
		const first = diffEdits([edit("1", "let b;\n"), edit("2", "let c;\n")], "a.ts");
		const again = diffEdits([edit("1", "let b;\n"), edit("2", "let d;\n"), edit("3", "let e;\n")], "a.ts", first);
		expect(again[0]).toBe(first[0]);
		expect(again[1]).not.toBe(first[1]);
		expect(again.map((d) => d.edit.newText)).toEqual(["let b;\n", "let d;\n", "let e;\n"]);
	});
});
