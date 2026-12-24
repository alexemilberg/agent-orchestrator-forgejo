/**
 * Images and files attached in a composer. Images are sent with the message
 * as `{mimeType, data}` (base64), so the agent sees them at once; any other
 * file is uploaded to the daemon, which tells the agent where it is. The
 * limits match the daemon's.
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

/** A file waiting in the composer; uploaded when the message is sent. */
export interface FileAttachment {
	/** Tells chips apart; not sent. */
	id: string;
	file: File;
}

/** How many images and files one message may carry together. */
export const MAX_ATTACHMENTS = 10;
/** The largest image as base64 (Claude's API refuses more than 5 MiB). */
export const MAX_IMAGE_BASE64 = 5 * 1024 * 1024;
/** The largest file, and the most a message's files may add up to. */
export const MAX_FILE_BYTES = 50 * 1024 * 1024;
export const MAX_MESSAGE_FILE_BYTES = 100 * 1024 * 1024;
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
 * The files a paste offers. A paste that also carries plain text (a
 * copy from Word or a spreadsheet puts a picture of it beside its text) is
 * left to paste as text.
 */
export function pastedFiles(data: Pick<DataTransfer, "files" | "getData">): File[] {
	if (data.getData("text/plain").trim() !== "") return [];
	return Array.from(data.files);
}

/** The files a drop carries, and whether it had folders (left out). Read it while the drop is handled: it is empty afterwards. */
export function droppedFiles(data: Pick<DataTransfer, "items">): { files: File[]; folders: boolean } {
	const files: File[] = [];
	let folders = false;
	for (const item of Array.from(data.items)) {
		if (item.kind !== "file") continue;
		if (item.webkitGetAsEntry()?.isDirectory) {
			folders = true;
			continue;
		}
		const file = item.getAsFile();
		if (file) files.push(file);
	}
	return { files, folders };
}

/** Why a file cannot be attached beside `others`, or null when it can. */
export function refusedFile(file: Pick<File, "name" | "size">, others: Pick<File, "size">[]): string | null {
	if (file.size === 0) return `${file.name} is empty.`;
	if (file.size > MAX_FILE_BYTES) return `${file.name} is larger than 50 MB.`;
	const total = others.reduce((sum, f) => sum + f.size, file.size);
	return total > MAX_MESSAGE_FILE_BYTES ? "A message's files can be at most 100 MB together." : null;
}

/** What is left in the field once `sent` has gone: anything typed meanwhile stays. */
export function unsentText(field: string, sent: string): string {
	return field.startsWith(sent) ? field.slice(sent.length).trimStart() : field;
}

/** A file's size for people: `340 B`, `12 KB`, `3.4 MB`. */
export function fileSize(bytes: number): string {
	if (bytes < 1024) return `${bytes} B`;
	const kb = bytes / 1024;
	if (Math.round(kb) < 1024) return `${Math.round(kb)} KB`;
	const mb = kb / 1024;
	return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
}

/** Those that fit beside `have` already attached, and whether any were left out. */
export function takeUpTo<T>(have: number, files: T[]): { take: T[]; dropped: boolean } {
	const room = Math.max(0, MAX_ATTACHMENTS - have);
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
