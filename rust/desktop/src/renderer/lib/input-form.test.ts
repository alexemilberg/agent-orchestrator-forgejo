import { describe, expect, it } from "vitest";
import { answerSummary, formComplete, formContent, formQuestions, pickOption } from "./input-form";

// The detail the daemon stores for Cursor's ask_question (see rust/crates/ao-daemon/src/cursor.rs).
const detail = {
	inputMode: "form",
	message: "A few choices",
	schema: {
		type: "object",
		required: ["db", "extras"],
		properties: {
			db: {
				title: "Which database?",
				type: "string",
				oneOf: [
					{ const: "pg", title: "Postgres" },
					{ const: "sqlite", title: "SQLite" },
				],
			},
			extras: {
				title: "Extras?",
				type: "array",
				items: {
					anyOf: [
						{ const: "auth", title: "Auth" },
						{ const: "logs", title: "Logs" },
					],
				},
			},
		},
	},
};

describe("input forms", () => {
	const questions = formQuestions(detail);

	it("reads the questions in order", () => {
		expect(questions).toEqual([
			{
				id: "db",
				prompt: "Which database?",
				multiple: false,
				options: [
					{ id: "pg", label: "Postgres" },
					{ id: "sqlite", label: "SQLite" },
				],
			},
			{
				id: "extras",
				prompt: "Extras?",
				multiple: true,
				options: [
					{ id: "auth", label: "Auth" },
					{ id: "logs", label: "Logs" },
				],
			},
		]);
		expect(formQuestions(undefined)).toEqual([]);
	});

	it("picks one answer, or toggles several", () => {
		let answers = pickOption({}, questions[0], "pg");
		answers = pickOption(answers, questions[0], "sqlite");
		expect(answers.db).toEqual(["sqlite"]);
		answers = pickOption(answers, questions[1], "auth");
		answers = pickOption(answers, questions[1], "logs");
		answers = pickOption(answers, questions[1], "auth");
		expect(answers.extras).toEqual(["logs"]);
	});

	it("is complete once every one-answer question has its answer", () => {
		expect(formComplete(questions, {})).toBe(false);
		expect(formComplete(questions, { db: ["pg"] })).toBe(true);
		expect(formContent(questions, { db: ["pg"] })).toEqual({ db: "pg", extras: [] });
		expect(formContent(questions, { db: ["pg"], extras: ["auth", "logs"] })).toEqual({ db: "pg", extras: ["auth", "logs"] });
	});

	it("summarises the answers given", () => {
		expect(answerSummary(questions, { db: "pg", extras: ["auth", "logs"] })).toBe("Which database? Postgres · Extras? Auth, Logs");
		expect(answerSummary(questions, { db: "pg", extras: [] })).toBe("Which database? Postgres · Extras? —");
		expect(answerSummary(questions, null)).toBe("");
	});
});
