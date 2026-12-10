import { cn } from "@/lib/utils";
import claudeCode from "../assets/agents/claude-code.svg";
import codex from "../assets/agents/codex.svg";
import cursorDark from "../assets/agents/cursor-dark.svg";
import cursorLight from "../assets/agents/cursor-light.svg";
import grokDark from "../assets/agents/grok-dark.svg";
import grokLight from "../assets/agents/grok-light.svg";
import opencodeDark from "../assets/agents/opencode-dark.svg";
import opencodeLight from "../assets/agents/opencode-light.svg";

/** Logos copied from frontend/src/renderer/assets/agents (the main app's AgentAvatar). */
const LOGOS: Record<string, string | { light: string; dark: string }> = {
	"claude-code": claudeCode,
	codex,
	opencode: { light: opencodeLight, dark: opencodeDark },
	cursor: { light: cursorLight, dark: cursorDark },
	grok: { light: grokLight, dark: grokDark },
};

/** An agent's logo, decorative, at the size beside a model name unless sized. */
export function AgentMark({ agent, className }: { agent: string; className?: string }) {
	const logo = LOGOS[agent];
	const size = cn("size-icon-base shrink-0", className);
	if (!logo) return <span aria-hidden="true" className={cn(size, "rounded-sm bg-muted")} />;
	if (typeof logo === "string") return <img src={logo} alt="" aria-hidden="true" className={size} />;
	return (
		<>
			<img src={logo.dark} alt="" aria-hidden="true" className={cn(size, "hidden dark:block")} />
			<img src={logo.light} alt="" aria-hidden="true" className={cn(size, "dark:hidden")} />
		</>
	);
}
