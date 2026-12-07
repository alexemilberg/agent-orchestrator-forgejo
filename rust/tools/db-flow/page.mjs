// Builds the page from a recording, and smoke-checks it by running the
// page's own script against a stub DOM for every moment.

import { readFileSync } from "node:fs";

/** The page: template.html with the recording embedded. */
export function buildPage({ template, base, steps }) {
	let json = JSON.stringify({ steps });
	// Readable, machine-independent paths: the throwaway folder becomes <tmp>.
	// It appears JSON-escaped once, and twice inside JSON stored as text.
	for (const form of [base.replaceAll("\\", "\\\\\\\\"), base.replaceAll("\\", "\\\\"), base]) json = json.split(form).join("<tmp>");
	json = json.replaceAll("</", "<\\/");
	return template.replace("/*DATA*/", json);
}

/** Renders every moment; returns the problems found (empty when fine). */
export function checkPage(html, stepIds) {
	const data = html.match(/<script id="data" type="application\/json">([\s\S]*?)<\/script>/)[1];
	const script = html.match(/<script>\n([\s\S]*?)<\/script>/)[1];
	const els = new Map();
	const el = (id) => {
		if (!els.has(id)) {
			els.set(id, {
				innerHTML: "", textContent: id === "data" ? data : "", value: 0, max: 0, disabled: false, open: false,
				dataset: {}, classList: { toggle() {} }, addEventListener() {}, showModal() {}, close() {},
			});
		}
		return els.get(id);
	};
	const saved = globalThis.document;
	globalThis.document = { getElementById: el, querySelector: () => el("__main"), querySelectorAll: () => [], addEventListener() {} };
	const problems = [];
	try {
		const { frames, go, META } = new Function(`${script}\nreturn { frames, go, META };`)();
		for (const id of stepIds) if (!META[id]) problems.push(`template.html has no explanation for step "${id}"`);
		for (let i = 0; i < frames.length; i++) {
			go(i);
			const shown = el("title").textContent + el("changes").innerHTML + el("left").innerHTML + el("right").innerHTML;
			if (shown.includes("undefined") || shown.includes("NaN")) problems.push(`moment ${i + 1} shows undefined or NaN`);
		}
		if (!problems.length && frames.length < stepIds.length) problems.push(`only ${frames.length} moments for ${stepIds.length} steps`);
		return { moments: frames.length, problems };
	} finally {
		globalThis.document = saved;
	}
}

export const readTemplate = (path) => readFileSync(path, "utf8");
