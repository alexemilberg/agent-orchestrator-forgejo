/**
 * An agent's structured questions (a `user_input` activity in "form" mode,
 * such as Cursor's ask_question): the daemon stores them as a JSON schema
 * with one required property per question, choices as `oneOf` (one answer)
 * or an array whose `items.anyOf` lists them (several).
 */

export interface InputOption {
	id: string;
	label: string;
}

export interface InputQuestion {
	id: string;
	prompt: string;
	multiple: boolean;
	options: InputOption[];
}

/** Chosen option ids per question. */
export type InputAnswers = Record<string, string[]>;

interface SchemaChoice {
	const?: unknown;
	title?: unknown;
}

function choices(list: unknown): InputOption[] {
	if (!Array.isArray(list)) return [];
	return (list as SchemaChoice[])
		.filter((c) => typeof c?.const === "string")
		.map((c) => ({ id: c.const as string, label: typeof c.title === "string" && c.title ? c.title : (c.const as string) }));
}

/** The questions in a `user_input` activity's detail, in order. */
export function formQuestions(detail: Record<string, unknown> | undefined): InputQuestion[] {
	const schema = detail?.schema as { properties?: Record<string, Record<string, unknown>>; required?: unknown } | undefined;
	const properties = schema?.properties ?? {};
	const order = Array.isArray(schema?.required) ? (schema.required as string[]) : Object.keys(properties);
	return order
		.filter((id) => properties[id])
		.map((id) => {
			const property = properties[id];
			const multiple = property.type === "array";
			const options = multiple ? choices((property.items as { anyOf?: unknown } | undefined)?.anyOf) : choices(property.oneOf);
			return { id, prompt: typeof property.title === "string" ? property.title : id, multiple, options };
		});
}

/** `answers` after picking `optionId`: it replaces a one-answer question's choice, and toggles in a several-answer one. */
export function pickOption(answers: InputAnswers, question: InputQuestion, optionId: string): InputAnswers {
	const current = answers[question.id] ?? [];
	if (!question.multiple) return { ...answers, [question.id]: [optionId] };
	const next = current.includes(optionId) ? current.filter((id) => id !== optionId) : [...current, optionId];
	return { ...answers, [question.id]: next };
}

/** Whether every one-answer question has its answer (several-answer ones may stay empty). */
export function formComplete(questions: InputQuestion[], answers: InputAnswers): boolean {
	return questions.every((q) => q.multiple || (answers[q.id]?.length ?? 0) === 1);
}

/** The `content` to send: an option id per one-answer question, a list per several-answer one. */
export function formContent(questions: InputQuestion[], answers: InputAnswers): Record<string, string | string[]> {
	const content: Record<string, string | string[]> = {};
	for (const q of questions) {
		const chosen = answers[q.id] ?? [];
		content[q.id] = q.multiple ? chosen : (chosen[0] ?? "");
	}
	return content;
}

/** "Which database? Postgres · Extras? Auth, Logs" for answered questions. */
export function answerSummary(questions: InputQuestion[], content: unknown): string {
	if (!content || typeof content !== "object") return "";
	const given = content as Record<string, unknown>;
	return questions
		.map((q) => {
			const value = given[q.id];
			const ids = Array.isArray(value) ? value : typeof value === "string" ? [value] : [];
			const labels = ids.map((id) => q.options.find((o) => o.id === id)?.label ?? String(id));
			return `${q.prompt} ${labels.length ? labels.join(", ") : "—"}`;
		})
		.join(" · ");
}
