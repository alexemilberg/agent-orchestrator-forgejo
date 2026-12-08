/**
 * A line diff of one edit's text before and after, for the file diff tab.
 * Myers' algorithm over what is left once the shared start and end are cut
 * off; past `maxEdits` the middle counts as wholly replaced, so a huge
 * rewrite stays quick.
 */

export type DiffLine = { kind: "same" | "add" | "del"; text: string; /** 1-based in the old text (not on an added line). */ oldNo?: number; /** 1-based in the new text (not on a removed line). */ newNo?: number };
/** A line, or a run of unchanged lines folded away. */
export type DiffRow = DiffLine | { kind: "gap"; count: number };

/** The lines of `text`; a final newline does not start another line, and `\r\n` counts as `\n`. */
export function splitLines(text: string): string[] {
	if (!text) return [];
	const lines = text.replace(/\r\n/g, "\n").split("\n");
	if (lines.at(-1) === "") lines.pop();
	return lines;
}

export function diffLines(oldText: string, newText: string, maxEdits = 4000): DiffLine[] {
	const a = splitLines(oldText);
	const b = splitLines(newText);
	let start = 0;
	while (start < a.length && start < b.length && a[start] === b[start]) start += 1;
	let end = 0;
	while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end += 1;
	const midA = a.slice(start, a.length - end);
	const midB = b.slice(start, b.length - end);
	const middle = myers(midA, midB, maxEdits) ?? [
		...midA.map((text): DiffLine => ({ kind: "del", text })),
		...midB.map((text): DiffLine => ({ kind: "add", text })),
	];
	return numbered([
		...a.slice(0, start).map((text): DiffLine => ({ kind: "same", text })),
		...middle,
		...a.slice(a.length - end).map((text): DiffLine => ({ kind: "same", text })),
	]);
}

/** The shortest edit script from `a` to `b`, or null past `max` edits. Deletions come before additions. */
function myers(a: string[], b: string[], max: number): DiffLine[] | null {
	const n = a.length;
	const m = b.length;
	if (n === 0 || m === 0) {
		return [...a.map((text): DiffLine => ({ kind: "del", text })), ...b.map((text): DiffLine => ({ kind: "add", text }))];
	}
	const limit = Math.min(n + m, max);
	const offset = limit + 1;
	const v = new Int32Array(2 * limit + 3);
	const trace: Int32Array[] = [];
	for (let d = 0; d <= limit; d += 1) {
		trace.push(v.slice());
		for (let k = -d; k <= d; k += 2) {
			let x = k === -d || (k !== d && v[offset + k - 1]! < v[offset + k + 1]!) ? v[offset + k + 1]! : v[offset + k - 1]! + 1;
			let y = x - k;
			while (x < n && y < m && a[x] === b[y]) {
				x += 1;
				y += 1;
			}
			v[offset + k] = x;
			if (x >= n && y >= m) return backtrack(a, b, trace, offset);
		}
	}
	return null;
}

function backtrack(a: string[], b: string[], trace: Int32Array[], offset: number): DiffLine[] {
	const out: DiffLine[] = [];
	let x = a.length;
	let y = b.length;
	for (let d = trace.length - 1; d >= 0; d -= 1) {
		const v = trace[d]!;
		const k = x - y;
		const prevK = k === -d || (k !== d && v[offset + k - 1]! < v[offset + k + 1]!) ? k + 1 : k - 1;
		const prevX = v[offset + prevK]!;
		const prevY = prevX - prevK;
		while (x > prevX && y > prevY) {
			out.push({ kind: "same", text: a[x - 1]! });
			x -= 1;
			y -= 1;
		}
		if (d > 0) {
			if (x === prevX) out.push({ kind: "add", text: b[y - 1]! });
			else out.push({ kind: "del", text: a[x - 1]! });
		}
		x = prevX;
		y = prevY;
	}
	return out.reverse();
}

/** The changed lines with `context` unchanged lines around each; longer unchanged runs fold into a gap. */
export function withContext(lines: readonly DiffLine[], context = 3): DiffRow[] {
	const keep = new Array<boolean>(lines.length).fill(false);
	lines.forEach((line, i) => {
		if (line.kind === "same") return;
		for (let j = Math.max(0, i - context); j <= Math.min(lines.length - 1, i + context); j += 1) keep[j] = true;
	});
	const out: DiffRow[] = [];
	let folded = 0;
	lines.forEach((line, i) => {
		if (keep[i]) {
			if (folded > 0) out.push({ kind: "gap", count: folded });
			folded = 0;
			out.push(line);
		} else {
			folded += 1;
		}
	});
	if (folded > 0 && out.length > 0) out.push({ kind: "gap", count: folded });
	return out;
}

/** Lines added and removed. */
export function countChanges(lines: readonly DiffLine[]): { additions: number; deletions: number } {
	let additions = 0;
	let deletions = 0;
	for (const line of lines) {
		if (line.kind === "add") additions += 1;
		else if (line.kind === "del") deletions += 1;
	}
	return { additions, deletions };
}

/** Numbers each line on its side(s): `oldNo` in the old text, `newNo` in the new. */
function numbered(lines: DiffLine[]): DiffLine[] {
	let oldNo = 0;
	let newNo = 0;
	return lines.map((line) => {
		if (line.kind === "add") return { ...line, newNo: ++newNo };
		if (line.kind === "del") return { ...line, oldNo: ++oldNo };
		return { ...line, oldNo: ++oldNo, newNo: ++newNo };
	});
}
