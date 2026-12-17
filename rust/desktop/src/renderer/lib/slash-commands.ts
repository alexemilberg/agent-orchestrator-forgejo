// The composer's `/` menu: when it opens, what it lists, and what a pick
// writes. Agents run a slash command only when the message starts with it
// (`/name args`), so the menu opens only for a slash at the very start, while
// the caret is still in that first word.

import type { ConversationSkill } from "../../shared/bridge";

/**
 * What is typed after the leading slash, up to the caret, while the caret is
 * still in the message's first word; otherwise `null` (no menu).
 */
export function slashQuery(text: string, caret: number): string | null {
	if (!text.startsWith("/") || caret < 1) return null;
	const typed = text.slice(1, caret);
	if (/\s/.test(typed)) return null;
	// A second slash is a path (`/usr/bin`), not a command.
	if (typed.includes("/")) return null;
	return typed;
}

/**
 * The commands matching `query`, best first: names that start with it, then
 * names that contain it, then descriptions that do, each in the agent's order.
 * Case does not matter. All of them: the panel scrolls, and a command left
 * off would be unreachable.
 */
export function matchCommands(commands: readonly ConversationSkill[], query: string): ConversationSkill[] {
	const q = query.toLowerCase();
	if (!q) return [...commands];
	// A name typed in full comes first, so Enter sends it (see `enterPicks`)
	// rather than completing a longer name the agent happened to list first.
	const exact: ConversationSkill[] = [];
	const prefix: ConversationSkill[] = [];
	const inName: ConversationSkill[] = [];
	const inDescription: ConversationSkill[] = [];
	for (const command of commands) {
		const name = command.name.toLowerCase();
		if (name === q) exact.push(command);
		else if (name.startsWith(q)) prefix.push(command);
		else if (name.includes(q)) inName.push(command);
		else if (command.description?.toLowerCase().includes(q)) inDescription.push(command);
	}
	return [...exact, ...prefix, ...inName, ...inDescription];
}

/**
 * Whether Enter should write the highlighted command over what was typed
 * rather than send the message. Only when its name contains what was typed
 * and is not exactly it: a command typed in full sends at once, and one
 * matched only by its description is not swapped in for the user's words.
 * (Tab always completes.)
 */
export function enterPicks(query: string, name: string): boolean {
	return !isFullName(query, name) && name.toLowerCase().includes(query.toLowerCase());
}

/** Whether `query` is `name` written out in full (case aside). */
export function isFullName(query: string, name: string): boolean {
	return query.toLowerCase() === name.toLowerCase();
}

/**
 * The message as the agent spells its command: a leading `/word` that names
 * one of `commands` in another case (`/Review`) is written as listed
 * (`/review`), since agents match names exactly. Anything else is unchanged.
 */
export function canonicalCommand(text: string, commands: readonly ConversationSkill[]): string {
	const word = /^\/(\S+)/.exec(text)?.[1];
	// A name the agent lists exactly as typed is that command, even when
	// another differs from it only in case.
	if (!word || commands.some((c) => c.name === word)) return text;
	const known = commands.find((c) => isFullName(word, c.name));
	return known && known.name !== word ? `/${known.name}${text.slice(1 + word.length)}` : text;
}

/**
 * The message with its leading `/word` replaced by `/name ` (keeping what
 * follows it), and where the caret goes: just after the inserted space.
 */
export function applyCommand(text: string, name: string): { text: string; caret: number } {
	const rest = text.replace(/^\/\S*/, "").replace(/^[^\S\n]+/, "");
	const head = `/${name} `;
	return { text: head + rest, caret: head.length };
}
