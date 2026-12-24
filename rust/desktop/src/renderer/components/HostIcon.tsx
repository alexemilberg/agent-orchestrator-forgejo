import { Monitor, Server } from "lucide-react";
import { cn } from "@/lib/utils";
import { isRemote } from "../hooks";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "./ui/tooltip";

/**
 * Where a chat runs, as an icon: a computer for this one, a server for a
 * remote host. The host's name is in the icon's tooltip. `id` is any qualified
 * id on that host (a chat's or a project's).
 */
export function HostIcon({ id, name, className }: { id: string; name: string; className?: string }) {
	const Icon = isRemote(id) ? Server : Monitor;
	return (
		<TooltipProvider>
			<Tooltip>
				<TooltipTrigger asChild>
					{/* The empty title keeps the row's own native tooltip from showing over this one. */}
					<span role="img" aria-label={`On ${name}`} title="" className={cn("inline-flex shrink-0", className)}>
						<Icon aria-hidden size={12} />
					</span>
				</TooltipTrigger>
				<TooltipContent side="top">{name}</TooltipContent>
			</Tooltip>
		</TooltipProvider>
	);
}
