import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ChatMarkdown } from "../components/ChatMarkdown";
import type { Element } from "hast";
import { MAX_HIGHLIGHT_CHARS, codeBlockInfo } from "./code-highlight";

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

describe("code block frame", () => {
	it("gives every block a header with its language, wrap and copy", () => {
		const html = render(fence("bash", "echo hi"));
		expect(html).toContain('class="chat-code');
		expect(html).toContain('data-wrap="false"');
		expect(html).toMatch(/<span[^>]*>bash<\/span>/);
		expect(html).toContain('aria-label="Wrap long lines"');
		expect(html).toContain('aria-pressed="false"');
		expect(html).toContain('aria-label="Copy code"');
		// Highlighting still applies inside the frame.
		expect(html).toContain('<span class="hljs-built_in">echo</span>');
	});

	it("labels an unlabelled block as text", () => {
		expect(render(fence("", "plain words"))).toMatch(/<span[^>]*>text<\/span>/);
	});

	it("frames each block on its own", () => {
		const html = render(`${fence("bash", "a")}\n\n${fence("ps1", "b")}`);
		expect(html.match(/class="chat-code/g)).toHaveLength(2);
		expect(html).toMatch(/<span[^>]*>ps1<\/span>/);
	});
});

describe("codeBlockInfo", () => {
	const span = (cls: string, value: string): Element => ({ type: "element", tagName: "span", properties: { className: [cls] }, children: [{ type: "text", value }] });
	const pre = (className: string[], children: Element["children"]): Element => ({
		type: "element",
		tagName: "pre",
		properties: {},
		children: [{ type: "element", tagName: "code", properties: { className }, children }],
	});

	it("reads the fence label as written and the code without highlighting or the last newline", () => {
		const node = pre(["hljs", "language-ps1"], [span("hljs-variable", "$x"), { type: "text", value: " = 1\r\n\tnext\n" }]);
		expect(codeBlockInfo(node)).toEqual({ language: "ps1", code: "$x = 1\r\n\tnext" });
	});

	it("has no language for an unlabelled fence, and no code without a code element", () => {
		expect(codeBlockInfo(pre([], [{ type: "text", value: "x\n" }]))).toEqual({ language: undefined, code: "x" });
		expect(codeBlockInfo({ type: "element", tagName: "pre", properties: {}, children: [] })).toEqual({ code: "" });
		expect(codeBlockInfo(undefined)).toEqual({ code: "" });
	});
});
