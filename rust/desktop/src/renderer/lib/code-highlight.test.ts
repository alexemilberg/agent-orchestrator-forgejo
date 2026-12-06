import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ChatMarkdown } from "../components/ChatMarkdown";
import { MAX_HIGHLIGHT_CHARS } from "./code-highlight";

const render = (text: string) => renderToStaticMarkup(createElement(ChatMarkdown, { text }));
const fence = (lang: string, code: string) => `\`\`\`${lang}\n${code}\n\`\`\``;

describe("code highlighting in replies", () => {
	it("colours a bash block", () => {
		const html = render(fence("bash", 'echo "hi" # greet'));
		expect(html).toContain('class="hljs language-bash"');
		expect(html).toContain('<span class="hljs-built_in">echo</span>');
		expect(html).toContain('<span class="hljs-string">&quot;hi&quot;</span>');
		expect(html).toContain('<span class="hljs-comment"># greet</span>');
	});

	it.each(["shell", "sh", "zsh", "console"])("reads a ```%s block of plain commands as bash", (lang) => {
		const html = render(fence(lang, 'npm install --save "x"'));
		expect(html).toContain('<span class="hljs-string">&quot;x&quot;</span>');
	});

	it("colours PowerShell and TypeScript", () => {
		expect(render(fence("powershell", "Get-ChildItem $env:TEMP"))).toContain('<span class="hljs-built_in">Get-ChildItem</span>');
		expect(render(fence("ps1", "$x = 1"))).toContain('<span class="hljs-variable">$x</span>');
		expect(render(fence("ts", "const n: number = 1;"))).toContain('<span class="hljs-keyword">const</span>');
	});

	it("leaves unlabelled, plain-text and unknown fences plain", () => {
		for (const html of [render(fence("", "const a = 1")), render(fence("text", "const a = 1")), render(fence("nosuchlang", "const a = 1"))]) {
			expect(html).toContain("const a = 1");
			expect(html).not.toContain("hljs-");
		}
	});

	it("never touches inline code", () => {
		const html = render("Run `echo hi` first.");
		expect(html).toContain("<code>echo hi</code>");
		expect(html).not.toContain("hljs");
	});

	it("renders a block over the size limit plain", () => {
		const html = render(fence("bash", `echo ${"x".repeat(MAX_HIGHLIGHT_CHARS)}`));
		expect(html).not.toContain("hljs-");
		expect(html).toContain("echo x");
	});
});
