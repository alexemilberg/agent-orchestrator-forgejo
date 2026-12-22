import { readFileSync } from "node:fs";
import { expect, it } from "vitest";

// Browsers drop a rule whose :has() holds another :has(). That once left the page bar's
// drag region on under a peeking sidebar, where it swallowed every click.
it("never nests :has() inside :has()", () => {
	const css = readFileSync(new URL("./styles.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
	const nested: string[] = [];
	for (let at = css.indexOf(":has("); at >= 0; at = css.indexOf(":has(", at + 1)) {
		let end = at + 5;
		for (let depth = 1; depth > 0 && end < css.length; end += 1) depth += css[end] === "(" ? 1 : css[end] === ")" ? -1 : 0;
		const inside = css.slice(at + 5, end);
		if (inside.includes(":has(")) nested.push(inside);
	}
	expect(nested).toEqual([]);
});
