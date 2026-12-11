import { useEffect, useState } from "react";
import { ImageOff, X } from "lucide-react";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { cn } from "@/lib/utils";
import type { ConversationMessage } from "../../shared/bridge";
import { api } from "../lib/api";
import { dataUrl, type ImageAttachment } from "../lib/attachments";

/** Every tile is this square, as in the old app's composer. */
const TILE = "relative size-14 shrink-0 rounded-lg border border-border bg-interactive-hover";

/**
 * Images this window sent, by the message's client id, so a message just
 * sent shows its images without asking the daemon for them again.
 */
const sentImages = new Map<string, string[]>();

export function rememberSentImages(clientMessageId: string, images: ImageAttachment[]) {
	if (images.length > 0) sentImages.set(clientMessageId, images.map(dataUrl));
}

/** Images already fetched, by `<session>/<message>/<index>`, for this run of the app. */
const fetched = new Map<string, Promise<string | null>>();

function loadImage(sessionId: string, messageId: string, index: number): Promise<string | null> {
	const key = `${sessionId}/${messageId}/${index}`;
	let image = fetched.get(key);
	if (!image) {
		image = api.getMessageImage(sessionId, messageId, index).then((res) => (res.ok ? dataUrl(res.data) : null));
		// A failure may pass (the daemon was restarting): ask again next time.
		void image.then((url) => url ?? fetched.delete(key));
		fetched.set(key, image);
	}
	return image;
}

/** The images waiting in the composer, each removable and openable. */
export function ComposerImages({ images, onRemove, disabled }: { images: ImageAttachment[]; onRemove: (id: string) => void; disabled?: boolean }) {
	if (images.length === 0) return null;
	return (
		<ul aria-label="Attached images" className="m-0 flex list-none flex-wrap gap-2 px-1.5 pt-2 pb-1">
			{images.map((image, i) => {
				const label = image.name || `Image ${i + 1}`;
				return (
					<li key={image.id} title={label} className={TILE}>
						<ImageButton src={dataUrl(image)} label={label} />
						<button
							type="button"
							aria-label={`Remove ${label}`}
							title="Remove"
							disabled={disabled}
							// Keep focus in the message field.
							onMouseDown={(e) => e.preventDefault()}
							onClick={() => onRemove(image.id)}
							className="absolute -top-1.5 -right-1.5 z-10 flex size-5 items-center justify-center rounded-full border border-border bg-secondary text-secondary-foreground hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-50"
						>
							<X aria-hidden className="size-3" strokeWidth={2.25} />
						</button>
					</li>
				);
			})}
		</ul>
	);
}

/** A sent message's images, right-aligned above its text. */
export function MessageImages({ sessionId, message }: { sessionId: string; message: ConversationMessage }) {
	const count = message.content?.filter((c) => c.type === "image").length ?? 0;
	if (count === 0) return null;
	const local = message.clientMessageId ? sentImages.get(message.clientMessageId) : undefined;
	return (
		<ul aria-label="Images" className="m-0 flex max-w-[85%] list-none flex-wrap justify-end gap-2 self-end p-0">
			{Array.from({ length: count }, (_, i) => (
				<li key={i} className={TILE}>
					<SentImage sessionId={sessionId} messageId={message.id} index={i} local={local?.[i]} />
				</li>
			))}
		</ul>
	);
}

function SentImage({ sessionId, messageId, index, local }: { sessionId: string; messageId: string; index: number; local?: string }) {
	const [src, setSrc] = useState<string | null | undefined>(local);
	useEffect(() => {
		if (local) return;
		let live = true;
		void loadImage(sessionId, messageId, index).then((url) => live && setSrc(url));
		return () => {
			live = false;
		};
	}, [sessionId, messageId, index, local]);
	const label = `Image ${index + 1}`;
	if (src === null) {
		return (
			<span role="img" aria-label={`${label} could not be loaded`} title="Could not load this image" className="flex size-full items-center justify-center text-passive">
				<ImageOff aria-hidden size={16} />
			</span>
		);
	}
	if (src === undefined) return <span aria-label={`Loading ${label}`} className="block size-full animate-pulse rounded-[inherit] motion-reduce:animate-none" />;
	return <ImageButton src={src} label={label} />;
}

/** A thumbnail that opens the image at full size. */
function ImageButton({ src, label }: { src: string; label: string }) {
	const [open, setOpen] = useState(false);
	return (
		<>
			<button
				type="button"
				aria-label={`Open ${label}`}
				onClick={() => setOpen(true)}
				className="block size-full cursor-zoom-in overflow-hidden rounded-[inherit] focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
			>
				<img src={src} alt="" draggable={false} className="size-full object-cover" />
			</button>
			<Dialog open={open} onOpenChange={setOpen}>
				<DialogContent className={cn("w-auto max-w-[90vw] p-2")}>
					<DialogTitle className="sr-only">{label}</DialogTitle>
					<img src={src} alt={label} className="block max-h-[85vh] max-w-[calc(90vw-1rem)] rounded-md object-contain" />
				</DialogContent>
			</Dialog>
		</>
	);
}
