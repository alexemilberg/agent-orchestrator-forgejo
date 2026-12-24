import { useRef, useState, type ClipboardEvent, type DragEvent, type ReactNode } from "react";
import { FileText, Paperclip, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { ConversationMessage } from "../../shared/bridge";
import { api, type Attached } from "../lib/api";
import {
	MAX_ATTACHMENTS,
	droppedFiles,
	fileSize,
	pastedFiles,
	refusedFile,
	takeUpTo,
	toAttachment,
	type FileAttachment,
	type ImageAttachment,
} from "../lib/attachments";
import { ComposerImages } from "./ChatImages";

export interface ComposerAttachments {
	images: ImageAttachment[];
	/** Nothing is attached. */
	empty: boolean;
	/** Images are still being read: wait before sending. */
	adding: boolean;
	/** Something is dragged over the composer that it would take. */
	dragging: boolean;
	/** Why something could not be attached. */
	error: string | null;
	/** For the composer's box. */
	dropProps: {
		onDragOver: (e: DragEvent) => void;
		onDragLeave: (e: DragEvent) => void;
		onDrop: (e: DragEvent) => void;
	};
	/** For its text field. */
	onPaste: (e: ClipboardEvent) => void;
	/** What is attached, each removable. Nothing when empty. */
	tiles: ReactNode;
	/** The paperclip. */
	button: ReactNode;
	/** Uploads the files to the daemon the message goes to; what the message then carries, or why not. */
	upload: (daemonId: string) => Promise<{ ok: true; attached: Attached } | { ok: false; message: string }>;
	clear: () => void;
}

/**
 * The images and files attached in a composer, by the paperclip, a drop or a
 * paste. Images go inside the message; any other file is uploaded when the
 * message is sent, so a file taken out again, or a chat never started, sends
 * nothing.
 */
export function useAttachments({ disabled, sending, onAdd }: { disabled: boolean; sending: boolean; /** Something was picked: an earlier send's error is over. */ onAdd: () => void }): ComposerAttachments {
	const [images, setImages] = useState<ImageAttachment[]>([]);
	const [files, setFiles] = useState<FileAttachment[]>([]);
	const [reading, setReading] = useState(0);
	const [dragging, setDragging] = useState(false);
	const [error, setError] = useState<string | null>(null);
	const input = useRef<HTMLInputElement>(null);
	const closed = disabled || sending;

	const add = async (picked: File[], folders = false) => {
		if (picked.length === 0 && !folders) return;
		onAdd();
		const { take, dropped } = takeUpTo(images.length + files.length + reading, picked);
		const problems: string[] = [];
		if (folders) problems.push("Folders can't be attached. Zip the folder first.");
		if (dropped) problems.push(`A message can carry at most ${MAX_ATTACHMENTS} files and images.`);
		const kept: File[] = files.map((f) => f.file);
		const addFile = (file: File) => {
			const refused = refusedFile(file, kept);
			if (refused) {
				problems.push(refused);
				return;
			}
			kept.push(file);
			setFiles((list) => [...list, { id: crypto.randomUUID(), file }]);
		};
		const pictures = take.filter((f) => f.type.startsWith("image/"));
		for (const file of take) if (!pictures.includes(file)) addFile(file);
		setError(problems.join(" ") || null);
		setReading((n) => n + pictures.length);
		for (const file of pictures) {
			try {
				const image = await toAttachment(file);
				setImages((list) => [...list, image]);
			} catch {
				// Not a picture this app can show (SVG, HEIC, damaged): the agent gets it as a file.
				addFile(file);
			} finally {
				setReading((n) => n - 1);
			}
		}
		setError(problems.join(" ") || null);
	};

	const takes = (e: DragEvent) => !closed && Array.from(e.dataTransfer.items).some((i) => i.kind === "file");

	const tiles =
		images.length + files.length === 0 ? null : (
			<div>
				<ComposerImages images={images} disabled={sending} onRemove={(id) => setImages((list) => list.filter((i) => i.id !== id))} />
				{files.length > 0 ? (
					<ul aria-label="Attached files" className="m-0 flex list-none flex-wrap gap-1.5 px-1.5 pt-1 pb-1">
						{files.map(({ id, file }) => (
							<li key={id}>
								<FileChip name={file.name} size={file.size}>
									<button
										type="button"
										aria-label={`Remove ${file.name}`}
										title="Remove"
										disabled={sending}
										// Keep focus in the message field.
										onMouseDown={(e) => e.preventDefault()}
										onClick={() => setFiles((list) => list.filter((f) => f.id !== id))}
										className="flex size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:bg-interactive-active hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-50"
									>
										<X aria-hidden className="size-3" />
									</button>
								</FileChip>
							</li>
						))}
					</ul>
				) : null}
			</div>
		);

	return {
		images,
		empty: images.length + files.length === 0,
		adding: reading > 0,
		dragging,
		error,
		dropProps: {
			onDragOver: (e) => {
				if (!takes(e)) return;
				e.preventDefault();
				e.dataTransfer.dropEffect = "copy";
				setDragging(true);
			},
			onDragLeave: (e) => {
				if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false);
			},
			onDrop: (e) => {
				setDragging(false);
				if (!takes(e)) return;
				e.preventDefault();
				const drop = droppedFiles(e.dataTransfer);
				void add(drop.files, drop.folders);
				e.currentTarget.querySelector("textarea")?.focus();
			},
		},
		onPaste: (e) => {
			const pasted = closed ? [] : pastedFiles(e.clipboardData);
			if (pasted.length === 0) return;
			e.preventDefault();
			void add(pasted);
		},
		tiles,
		button: (
			<>
				<Button variant="quiet" size="icon-sm" aria-label="Attach files" title="Attach files" disabled={closed} onClick={() => input.current?.click()}>
					<Paperclip />
				</Button>
				<input
					ref={input}
					type="file"
					multiple
					hidden
					onChange={(e) => {
						const picked = Array.from(e.target.files ?? []);
						// So the same file can be picked again after it is removed.
						e.target.value = "";
						void add(picked);
					}}
				/>
			</>
		),
		upload: async (daemonId) => {
			const ids: string[] = [];
			for (const { file } of files) {
				try {
					const res = await api.uploadFile(daemonId, file);
					if (!res.ok) return { ok: false, message: `Could not attach ${file.name}: ${res.error.message}` };
					ids.push(res.data.file.id);
				} catch {
					return { ok: false, message: `${file.name} can no longer be read. Remove it, or attach it again.` };
				}
			}
			return {
				ok: true,
				attached: {
					...(images.length > 0 ? { attachments: images.map(({ mimeType, data }) => ({ mimeType, data })) } : {}),
					...(ids.length > 0 ? { files: ids } : {}),
				},
			};
		},
		clear: () => {
			setImages([]);
			setFiles([]);
			setError(null);
		},
	};
}

/** A sent message's files, right-aligned above its text. */
export function MessageFiles({ message }: { message: ConversationMessage }) {
	if (!message.files?.length) return null;
	return (
		<ul aria-label="Files" className="m-0 flex max-w-[85%] list-none flex-wrap justify-end gap-1.5 self-end p-0">
			{message.files.map((f) => (
				<li key={f.id}>
					<FileChip name={f.name} size={f.size} />
				</li>
			))}
		</ul>
	);
}

/** A file's name and size; `children` is its action. */
function FileChip({ name, size, children }: { name: string; size: number; children?: ReactNode }) {
	return (
		<span title={name} className="flex h-7 max-w-64 items-center gap-1.5 rounded-md border border-border bg-interactive-hover pr-1 pl-2 text-label text-foreground">
			<FileText aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
			<span className="min-w-0 truncate">{name}</span>
			<span className="shrink-0 pr-1 text-caption text-muted-foreground">{fileSize(size)}</span>
			{children}
		</span>
	);
}
