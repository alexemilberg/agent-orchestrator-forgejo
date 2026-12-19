import { describe, expect, it } from "vitest";
import type { AgentQuestion } from "../../shared/bridge";
import { answerText, approvalQuestions, buildAnswers, draftAnswer, EMPTY_DRAFT, toggleOption, toggleOther } from "./agent-questions";

const single: AgentQuestion = { question: "Which database?", options: [{ label: "SQLite" }, { label: "Postgres" }] };
const multi: AgentQuestion = { question: "Which parts?", multiSelect: true, options: [{ label: "API" }, { label: "UI" }, { label: "Tests" }] };

describe("approvalQuestions", () => {
	it("reads the questions, or null for a plain permission request", () => {
		expect(approvalQuestions({ questions: [single, { bogus: true }] })).toEqual([single]);
		expect(approvalQuestions({})).toBeNull();
		expect(approvalQuestions(undefined)).toBeNull();
		expect(approvalQuestions({ questions: [] })).toBeNull();
	});
});

describe("drafts", () => {
	it("holds one answer for a single choice, and Other replaces the label", () => {
		let d = toggleOption(single, EMPTY_DRAFT, "SQLite");
		d = toggleOption(single, d, "Postgres");
		expect(draftAnswer(single, d)).toBe("Postgres");
		d = toggleOther(single, d);
		expect(d.selected).toEqual([]);
		expect(draftAnswer(single, d)).toBeNull();
		expect(draftAnswer(single, { ...d, otherText: "  DuckDB " })).toBe("DuckDB");
	});

	it("toggles labels on a multi-select, in the order offered, with the user's words last", () => {
		let d = toggleOption(multi, EMPTY_DRAFT, "Tests");
		d = toggleOption(multi, d, "API");
		d = toggleOption(multi, d, "UI");
		d = toggleOption(multi, d, "UI");
		expect(draftAnswer(multi, d)).toEqual(["API", "Tests"]);
		d = { ...toggleOther(multi, d), otherText: "Docs" };
		expect(draftAnswer(multi, d)).toEqual(["API", "Tests", "Docs"]);
		expect(draftAnswer(multi, EMPTY_DRAFT)).toBeNull();
	});
});

describe("buildAnswers", () => {
	it("needs every question answered", () => {
		const drafts = { [single.question]: toggleOption(single, EMPTY_DRAFT, "SQLite") };
		expect(buildAnswers([single, multi], drafts)).toBeNull();
		const all = { ...drafts, [multi.question]: toggleOption(multi, EMPTY_DRAFT, "UI") };
		expect(buildAnswers([single, multi], all)).toEqual({ "Which database?": "SQLite", "Which parts?": ["UI"] });
	});
});

describe("answerText", () => {
	it("joins a list", () => {
		expect(answerText(["API", "UI"])).toBe("API, UI");
		expect(answerText("SQLite")).toBe("SQLite");
		expect(answerText(undefined)).toBe("No answer");
	});
});
