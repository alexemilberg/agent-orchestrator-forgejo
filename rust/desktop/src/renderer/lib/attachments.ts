/**
 * Images pasted or dropped into the composer, sent with a message as
 * `{mimeType, data}` (base64). The limits match the daemon's.
 */

export interface ImageAttachment {
	/** Tells tiles apart; not sent. */
	id: string;
	mimeType: string;
	/** The image, base64-encoded. */
	data: string;
	/** The file's name, when it had one, for the tile's label. */
	name: string;
}

/** How many images one message may carry. */
export const MAX_IMAGES = 10;
/** The largest image as base64 (Claude's API refuses more than 5 MiB). */
export const MAX_IMAGE_BASE64 = 5 * 1024 * 1024;
/** The image types agents take as they are; others are converted to PNG. */
export const IMAGE_TYPES: readonly string[] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
/** Claude scales images down to about this long edge anyway. */
const MAX_EDGE = 2048;

export function dataUrl(image: { mimeType: string; data: string }): string {
	return `data:${image.mimeType};base64,${image.data}`;
}

/** A `data:<type>;base64,<data>` URL split into its parts; null for anything else. */
export function parseDataUrl(url: string): { mimeType: string; data: string } | null {
	const match = /^data:([^;,]+);base64,(.*)$/s.exec(url);
	return match ? { mimeType: match[1], data: match[2] } : null;
}

/**
 * The image files a paste offers. A paste that also carries plain text (a
 * copy from Word or a spreadsheet puts a picture of it beside its text) is
 * left to paste as text.
 */
export function pastedImages(data: Pick<DataTransfer, "files" | "getData">): File[] {
	if (data.getData("text/plain").trim() !== "") return [];
	return droppedImages(data);
}

/** The image files among dropped or pasted files. */
export function droppedImages(data: Pick<DataTransfer, "files">): File[] {
	return Array.from(data.files).filter((f) => f.type.startsWith("image/"));
}

/** The images that fit beside `have` already attached, and whether any were left out. */
export function takeUpTo<T>(have: number, files: T[]): { take: T[]; dropped: boolean } {
	const room = Math.max(0, MAX_IMAGES - have);
	return { take: files.slice(0, room), dropped: files.length > room };
}

function readAsDataUrl(blob: Blob): Promise<string> {
	return new Promise((resolve, reject) => {
		const reader = new FileReader();
		reader.onload = () => resolve(String(reader.result));
		reader.onerror = () => reject(reader.error ?? new Error("Could not read the image."));
		reader.readAsDataURL(blob);
	});
}

/**
 * Re-encodes an image the agent would not take as it is (another type, or
 * too big): scaled to a long edge of at most 2048 px, as PNG, or as JPEG when
 * PNG is still too big, smaller each time until it fits.
 */
async function reencode(file: Blob): Promise<{ mimeType: string; data: string }> {
	const bitmap = await createImageBitmap(file);
	try {
		let scale = Math.min(1, MAX_EDGE / Math.max(bitmap.width, bitmap.height));
		for (let attempt = 0; attempt < 6; attempt++) {
			const canvas = document.createElement("canvas");
			canvas.width = Math.max(1, Math.round(bitmap.width * scale));
			canvas.height = Math.max(1, Math.round(bitmap.height * scale));
			const ctx = canvas.getContext("2d");
			if (!ctx) break;
			ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
			for (const [type, quality] of [
				["image/png", undefined],
				["image/jpeg", 0.85],
			] as const) {
				const parts = parseDataUrl(canvas.toDataURL(type, quality));
				if (parts && parts.mimeType === type && parts.data.length <= MAX_IMAGE_BASE64) return parts;
			}
			scale *= 0.7;
		}
	} finally {
		bitmap.close();
	}
	throw new Error("This image is too large to send.");
}

/** A pasted or dropped file as an attachment, converted when it must be. */
export async function toAttachment(file: File): Promise<ImageAttachment> {
	let parts = IMAGE_TYPES.includes(file.type) ? parseDataUrl(await readAsDataUrl(file)) : null;
	if (!parts || parts.data.length > MAX_IMAGE_BASE64) parts = await reencode(file);
	return { id: crypto.randomUUID(), name: file.name, ...parts };
}
