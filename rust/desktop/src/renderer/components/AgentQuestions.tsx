import { useId, useState, type ReactNode } from "react";
import { MessageCircleQuestion } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import type { AgentQuestion, ApprovalOption, ConversationActivity } from "../../shared/bridge";
import { api } from "../lib/api";
import { answerText, buildAnswers, EMPTY_DRAFT, toggleOption, toggleOther, type QuestionDraft, type QuestionDrafts } from "../lib/agent-questions";

/**
 * An approval where the agent asks the user questions (Claude Code's
 * AskUserQuestion): one group of choices per question, single or multiple,
 * each with an "Other" that takes the user's own words. Submit sends the
 * answers with the request's allow option; Skip its reject option. Once
 * decided it stays in the conversation as a record of the answers.
 */
export function AgentQuestions({
	activity,
	questions,
	sessionId,
	agentName,
}: {
	activity: ConversationActivity;
	questions: AgentQuestion[];
	sessionId: string;
	agentName: string;
}) {
	const [drafts, setDrafts] = useState<QuestionDrafts>({});
	const [sending, setSending] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const options = activity.detail?.options ?? [];
	const submit = options.find((o) => o.kind.startsWith("allow"));
	const skip = options.find((o) => o.kind.startsWith("reject"));

	if (activity.status !== "pending") return <AnsweredQuestions activity={activity} questions={questions} options={options} />;

	const answers = buildAnswers(questions, drafts);
	const decide = async (option: ApprovalOption | undefined, withAnswers: boolean) => {
		if (!activity.requestId || !option) return;
		setSending(option.id);
		setError(null);
		const res = await api.resolveApproval(sessionId, activity.requestId, option.id, withAnswers ? (answers ?? undefined) : undefined);
		if (!res.ok) {
			setError(res.error.message);
			setSending(null);
		}
	};
	const update = (question: string, change: (draft: QuestionDraft) => QuestionDraft) =>
		setDrafts((current) => ({ ...current, [question]: change(current[question] ?? EMPTY_DRAFT) }));

	return (
		<form
			aria-label={`Questions from ${agentName}`}
			className="flex flex-col gap-4 rounded-lg bg-card p-3"
			onSubmit={(e) => {
				e.preventDefault();
				if (answers) void decide(submit, true);
			}}
		>
			<div className="flex items-center gap-2 text-body">
				<MessageCircleQuestion aria-hidden size={16} className="shrink-0 text-status-in-review" />
				<span>
					{agentName} {questions.length === 1 ? "has a question" : `has ${questions.length} questions`}
				</span>
			</div>
			{questions.map((q) => (
				<QuestionField
					key={q.question}
					question={q}
					draft={drafts[q.question] ?? EMPTY_DRAFT}
					disabled={sending !== null}
					onChange={(change) => update(q.question, change)}
				/>
			))}
			<div className="flex flex-wrap items-center gap-2 pl-6">
				<Button type="submit" size="sm" variant="primary" disabled={!answers || !submit || sending !== null}>
					{sending === submit?.id ? "…" : (submit?.name ?? "Submit answers")}
				</Button>
				{skip ? (
					<Button type="button" size="sm" variant="secondary" disabled={sending !== null} onClick={() => void decide(skip, false)}>
						{sending === skip.id ? "…" : skip.name}
					</Button>
				) : null}
				{!answers ? <span className="text-caption text-muted-foreground">Answer every question to submit.</span> : null}
			</div>
			{error ? (
				<p role="alert" className="m-0 pl-6 text-label text-destructive">
					{error}
				</p>
			) : null}
		</form>
	);
}

function QuestionField({
	question,
	draft,
	disabled,
	onChange,
}: {
	question: AgentQuestion;
	draft: QuestionDraft;
	disabled: boolean;
	onChange: (change: (draft: QuestionDraft) => QuestionDraft) => void;
}) {
	const name = useId();
	const type = question.multiSelect ? "checkbox" : "radio";
	return (
		<fieldset disabled={disabled} className="m-0 flex min-w-0 flex-col gap-1.5 border-0 p-0 pl-6">
			<legend className="mb-1.5 flex flex-wrap items-baseline gap-x-2 p-0 text-body">
				{question.header ? <span className="text-caption tracking-wide text-muted-foreground uppercase">{question.header}</span> : null}
				<span className="font-medium">{question.question}</span>
				{question.multiSelect ? <span className="text-caption text-muted-foreground">Pick any</span> : null}
			</legend>
			{question.options.map((option) => (
				<ChoiceRow
					key={option.label}
					type={type}
					name={name}
					checked={draft.selected.includes(option.label)}
					onToggle={() => onChange((d) => toggleOption(question, d, option.label))}
				>
					<span className="font-medium">{option.label}</span>
					{option.description ? <span className="text-muted-foreground">{option.description}</span> : null}
				</ChoiceRow>
			))}
			<ChoiceRow type={type} name={name} checked={draft.other} onToggle={() => onChange((d) => toggleOther(question, d))}>
				<span className="font-medium">Other</span>
				<span className="text-muted-foreground">Answer in your own words</span>
			</ChoiceRow>
			{draft.other ? (
				<Input
					autoFocus
					aria-label={`Your answer to: ${question.question}`}
					placeholder="Your answer"
					value={draft.otherText}
					onChange={(e) => {
						const otherText = e.target.value;
						onChange((d) => ({ ...d, otherText }));
					}}
					className="ml-6 w-auto"
				/>
			) : null}
		</fieldset>
	);
}

function ChoiceRow({
	type,
	name,
	checked,
	onToggle,
	children,
}: {
	type: "radio" | "checkbox";
	name: string;
	checked: boolean;
	onToggle: () => void;
	children: ReactNode;
}) {
	return (
		<label
			className={cn(
				"flex cursor-pointer items-start gap-2.5 rounded-md px-2 py-1.5 text-label",
				"hover:bg-interactive-hover has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-ring",
				checked && "bg-interactive-active hover:bg-interactive-active",
			)}
		>
			<input type={type} name={name} checked={checked} onChange={onToggle} className="mt-0.5 size-3.5 shrink-0 accent-primary outline-none" />
			<span className="flex min-w-0 flex-col gap-0.5">{children}</span>
		</label>
	);
}

/** A decided question request: what was answered, or that it was skipped or never answered. */
function AnsweredQuestions({ activity, questions, options }: { activity: ConversationActivity; questions: AgentQuestion[]; options: ApprovalOption[] }) {
	const chosen = options.find((o) => o.id === activity.detail?.decision);
	const answers = activity.detail?.answers;
	const heading =
		activity.status !== "resolved" ? "Not answered (the turn ended)" : chosen?.kind.startsWith("allow") && answers ? "Answered" : "Skipped";
	return (
		<div className="flex flex-col gap-1 text-label text-muted-foreground">
			<div className="flex items-center gap-2">
				<MessageCircleQuestion aria-hidden size={14} className="shrink-0" />
				<span>{heading}</span>
			</div>
			{heading === "Answered" ? (
				<dl className="m-0 ml-5.5 grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
					{questions.map((q) => (
						<div key={q.question} className="contents">
							<dt className="truncate">{q.header ?? q.question}</dt>
							<dd className="m-0 text-foreground">{answerText(answers?.[q.question])}</dd>
						</div>
					))}
				</dl>
			) : (
				<span className="ml-5.5 truncate">{activity.summary}</span>
			)}
		</div>
	);
}
