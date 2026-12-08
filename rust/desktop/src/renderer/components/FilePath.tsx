/** A file path in one row: the folder dimmed and giving way first, then the name. */
export function FilePath({ path }: { path: string }) {
	const cut = path.lastIndexOf("/");
	const dir = cut >= 0 ? path.slice(0, cut + 1) : "";
	const name = cut >= 0 ? path.slice(cut + 1) : path;
	return (
		<span className="flex min-w-0 flex-1 font-mono text-caption">
			{/* Right-to-left so a long folder loses its start; the marks keep the slashes in place. */}
			{dir ? <span className="min-w-0 truncate text-passive [direction:rtl]">{`‎${dir}‎`}</span> : null}
			{/* Never shrinks before the folder, but is capped at the row so a long name ellipsizes. */}
			<span className="max-w-full shrink-0 truncate">{name}</span>
		</span>
	);
}
