import { memo, type ReactNode } from "react";
import type { ElementContent } from "hast";
import { cn } from "@/lib/utils";
import type { DiffedEdit, Highlighted } from "../lib/diffed-edit";
import { withContext, type DiffLine } from "../lib/line-diff";

export function DiffNote({ children }: { children: ReactNode }) {
	return <div className="px-4 py-3 font-sans text-label text-muted-foreground">{children}</div>;
}

/** The changed lines with some context, or a note saying why there are none. `numbers`: the text is the whole file, so its line numbers are the file's. */
export const DiffLines = memo(function DiffLines({ diff, numbers, omittedNote, unchangedNote }: { diff: DiffedEdit; numbers: boolean; omittedNote: string; unchangedNote: string }) {
	const rows = diff.lines ? withContext(diff.lines) : null;
	if (rows === null) return <DiffNote>{omittedNote}</DiffNote>;
	if (rows.length === 0) return <DiffNote>{unchangedNote}</DiffNote>;
	return (
		<div className="code-highlight py-1">
			{rows.map((row, i) =>
				row.kind === "gap" ? (
					<div key={i} className="flex bg-card/50 text-passive select-none">
						<span className="w-12 shrink-0" />
						<span className="px-2">{`⋯ ${row.count} unchanged ${row.count === 1 ? "line" : "lines"}`}</span>
					</div>
				) : (
					<div key={i} className={cn("flex pr-6", row.kind === "add" && "bg-success/10", row.kind === "del" && "bg-error/10")}>
						<span className="w-12 shrink-0 pr-2 text-right tabular-nums text-passive select-none">{numbers ? (row.kind === "del" ? row.oldNo : row.newNo) : ""}</span>
						<span
							aria-label={row.kind === "add" ? "Added" : row.kind === "del" ? "Removed" : undefined}
							className={cn("w-5 shrink-0 text-center select-none", row.kind === "add" ? "text-success" : row.kind === "del" ? "text-error" : "text-passive")}
						>
							{row.kind === "add" ? "+" : row.kind === "del" ? "−" : ""}
						</span>
						<span className="whitespace-pre">
							<LineText line={row} code={diff.code} />
						</span>
					</div>
				),
			)}
		</div>
	);
});

/** A diff line's text, coloured when its side of the edit was highlighted. */
function LineText({ line, code }: { line: DiffLine; code: Highlighted }) {
	const nodes = line.kind === "del" ? code.old?.[line.oldNo! - 1] : code.new?.[line.newNo! - 1];
	return <>{nodes?.length ? nodes.map(renderNode) : line.text || " "}</>;
}

function renderNode(node: ElementContent, key: number): ReactNode {
	if (node.type === "text") return node.value;
	if (node.type !== "element") return null;
	const classes = node.properties.className;
	return (
		<span key={key} className={Array.isArray(classes) ? classes.join(" ") : undefined}>
			{node.children.map(renderNode)}
		</span>
	);
}
