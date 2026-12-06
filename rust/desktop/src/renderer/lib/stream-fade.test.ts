import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ChatMarkdown } from "../components/ChatMarkdown";

const render = (text: string, streaming: boolean) => renderToStaticMarkup(createElement(ChatMarkdown, { text, streaming }));
const words = (html: string) => [...html.matchAll(/<span class="stream-word">([^<]*)<\/span>/g)].map((m) => m[1]);

describe("streamed text fades in", () => {
	it("wraps each word of a streaming reply, keeping the spaces between", () => {
		const html = render("Hello there, **bold move** and [a link](https://example.com).", true);
		expect(words(html)).toEqual(["Hello", "there,", "bold", "move", "and", "a", "link", "."]);
		expect(html).toContain('data-streaming="true"');
		expect(html).toContain('<span class="stream-word">Hello</span> <span class="stream-word">there,</span>');
	});

	it("appending text leaves the earlier words in place, in order", () => {
		const before = words(render("One two", true));
		const after = words(render("One two three four", true));
		expect(after.slice(0, before.length)).toEqual(before);
		expect(after).toEqual(["One", "two", "three", "four"]);
	});

	it("leaves code alone", () => {
		const html = render("Run `cargo test` now:\n\n```bash\necho hi\n```", true);
		expect(words(html)).toEqual(["Run", "now:"]);
		expect(html).toContain("<code>cargo test</code>");
		expect(html).toContain('<span class="hljs-built_in">echo</span>');
	});

	it("renders a finished reply without the spans", () => {
		const html = render("Hello there", false);
		expect(html).not.toContain("stream-word");
		expect(html).not.toContain("data-streaming");
	});
});
