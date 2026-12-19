import type { AgentQuestion, QuestionAnswers } from "../../shared/bridge";

/**
 * What the user has picked for one question so far: the offered labels, and
 * their own words when they chose "Other" (the agent offers no such option;
 * the form always adds one).
 */
export interface QuestionDraft {
	selected: string[];
	other: boolean;
	otherText: string;
}

export type QuestionDrafts = Record<string, QuestionDraft>;

export const EMPTY_DRAFT: QuestionDraft = { selected: [], other: false, otherText: "" };

/** The questions on an approval, or null when it is an ordinary permission request. Malformed entries are dropped. */
export function approvalQuestions(detail: { questions?: unknown } | undefined): AgentQuestion[] | null {
	if (!Array.isArray(detail?.questions)) return null;
	const questions = detail.questions.filter(
		(q): q is AgentQuestion => typeof q === "object" && q !== null && typeof q.question === "string" && Array.isArray(q.options),
	);
	return questions.length > 0 ? questions : null;
}

/**
 * Picks or unpicks an offered label. A single-choice question holds one
 * answer, so picking a label there drops "Other"; a multi-select toggles it.
 */
export function toggleOption(question: AgentQuestion, draft: QuestionDraft, label: string): QuestionDraft {
	if (!question.multiSelect) return { ...draft, selected: [label], other: false };
	const selected = draft.selected.includes(label) ? draft.selected.filter((l) => l !== label) : [...draft.selected, label];
	return { ...draft, selected };
}

/** Turns "Other" on or off; on a single-choice question it replaces the picked label. */
export function toggleOther(question: AgentQuestion, draft: QuestionDraft): QuestionDraft {
	const other = !draft.other;
	return question.multiSelect ? { ...draft, other } : { ...draft, other, selected: other ? [] : draft.selected };
}

/**
 * One question's answer, or null while it has none: the picked label (or the
 * user's words) for a single choice; for a multi-select, the picked labels in
 * the order offered, then the user's words.
 */
export function draftAnswer(question: AgentQuestion, draft: QuestionDraft | undefined): string | string[] | null {
	if (!draft) return null;
	const own = draft.other ? draft.otherText.trim() : "";
	if (!question.multiSelect) return own || (draft.other ? null : (draft.selected[0] ?? null));
	const picked = question.options.map((o) => o.label).filter((l) => draft.selected.includes(l));
	const all = own ? [...picked, own] : picked;
	return all.length > 0 ? all : null;
}

/** The answers to send, keyed by question text, or null until every question has one. */
export function buildAnswers(questions: AgentQuestion[], drafts: QuestionDrafts): QuestionAnswers | null {
	const answers: QuestionAnswers = {};
	for (const q of questions) {
		const answer = draftAnswer(q, drafts[q.question]);
		if (answer === null) return null;
		answers[q.question] = answer;
	}
	return answers;
}

/** An answer as one line of text, for the record of an answered request. */
export function answerText(answer: string | string[] | undefined): string {
	if (answer === undefined) return "No answer";
	return Array.isArray(answer) ? answer.join(", ") : answer;
}
