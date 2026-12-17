import { describe, expect, it } from "vitest";
import { MAX_IMAGES, dataUrl, droppedImages, parseDataUrl, pastedImages, takeUpTo } from "./attachments";

const png = new File([new Uint8Array([1, 2, 3])], "shot.png", { type: "image/png" });
const text = new File(["hi"], "notes.txt", { type: "text/plain" });

function clipboard(files: File[], plain = "") {
	return { files: files as unknown as FileList, getData: (type: string) => (type === "text/plain" ? plain : "") };
}

describe("attachments", () => {
	it("round-trips a data URL", () => {
		const image = { mimeType: "image/png", data: "iVBORw0KGgo=" };
		expect(parseDataUrl(dataUrl(image))).toEqual(image);
		expect(parseDataUrl("data:text/plain,hello")).toBeNull();
		expect(parseDataUrl("https://example.com/a.png")).toBeNull();
	});

	it("takes a paste's images, unless it is text with a picture of itself", () => {
		expect(pastedImages(clipboard([png, text]))).toEqual([png]);
		expect(pastedImages(clipboard([png], "Cell A1"))).toEqual([]);
		expect(pastedImages(clipboard([png], "  \n"))).toEqual([png]);
		expect(droppedImages(clipboard([text]))).toEqual([]);
	});

	it("keeps to the per-message limit", () => {
		expect(takeUpTo(0, [1, 2])).toEqual({ take: [1, 2], dropped: false });
		expect(takeUpTo(MAX_IMAGES - 1, [1, 2])).toEqual({ take: [1], dropped: true });
		expect(takeUpTo(MAX_IMAGES, [1])).toEqual({ take: [], dropped: true });
	});
});
