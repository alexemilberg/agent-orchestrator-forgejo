import type { ReactNode } from "react";
import { CircleAlert, Info, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { SidebarToggle, useHeaderSidebarToggle } from "./SidebarToggle";

export interface Notice {
	tone: "error" | "info";
	message: string;
	/** A concrete next step from the daemon, shown as code. */
	fix?: string;
	/** What the notice is about, e.g. the folder that was picked. */
	subject?: string;
}

/** The center surface: a 36px topbar, then one centered column, or with `fill` the whole area (the board). */
export function Page({
	title,
	actions,
	notice,
	onDismissNotice,
	fill = false,
	children,
}: {
	title: string;
	fill?: boolean;
	actions?: ReactNode;
	notice?: Notice | null;
	onDismissNotice?: () => void;
	children: ReactNode;
}) {
	const headerToggle = useHeaderSidebarToggle();
	return (
		<>
			<header className={cn("page-drag flex h-9 shrink-0 items-center justify-between gap-2 border-b border-border pr-2", headerToggle ? "pl-1.5" : "pl-4")}>
				<div className="flex min-w-0 items-center gap-1.5">
					<SidebarToggle when="closed" />
					<span className="truncate text-control font-medium">{title}</span>
				</div>
				{actions ? <div className="flex shrink-0 items-center gap-1">{actions}</div> : null}
			</header>
			{fill ? (
				<div className="flex min-h-0 flex-1 flex-col">{children}</div>
			) : (
				<div className="flex flex-1 justify-center overflow-auto px-6 py-10">
					<div className="flex w-full max-w-[640px] flex-col gap-6">
						{notice ? <NoticeBanner notice={notice} onDismiss={onDismissNotice} /> : null}
						{children}
					</div>
				</div>
			)}
		</>
	);
}

function NoticeBanner({ notice, onDismiss }: { notice: Notice; onDismiss?: () => void }) {
	const Icon = notice.tone === "error" ? CircleAlert : Info;
	return (
		<div
			role={notice.tone === "error" ? "alert" : "status"}
			className="flex items-start gap-2 rounded-md bg-card py-2.5 pr-1.5 pl-3 text-body"
		>
			<Icon aria-hidden size={16} className={cn("mt-0.5 shrink-0", notice.tone === "error" ? "text-destructive" : "text-muted-foreground")} />
			<div className="flex min-w-0 flex-1 flex-col gap-1">
				<p className="m-0">{notice.message}</p>
				{notice.subject ? <p className="m-0 break-all font-mono text-label text-muted-foreground">{notice.subject}</p> : null}
				{notice.fix ? <p className="m-0 text-label text-muted-foreground">{notice.fix}</p> : null}
			</div>
			{onDismiss ? (
				<Button variant="quiet" size="icon-xs" aria-label="Dismiss" title="Dismiss" onClick={onDismiss}>
					<X />
				</Button>
			) : null}
		</div>
	);
}

export function DetailList({ children }: { children: ReactNode }) {
	return <dl className="m-0 grid grid-cols-[max-content_1fr] gap-x-6 gap-y-2 text-body">{children}</dl>;
}

export function DetailRow({ label, value, mono = false, muted = false }: { label: string; value: string; mono?: boolean; muted?: boolean }) {
	return (
		<>
			<dt className="text-muted-foreground">{label}</dt>
			<dd className={cn("m-0", mono && "break-all font-mono text-label tabular-nums", muted && "text-muted-foreground")}>{value}</dd>
		</>
	);
}
