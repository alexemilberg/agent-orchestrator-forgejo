import { describe, expect, it } from "vitest";
import { MAX_ATTACHMENTS, MAX_FILE_BYTES, dataUrl, droppedFiles, fileSize, parseDataUrl, pastedFiles, refusedFile, takeUpTo, unsentText } from "./attachments";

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

	it("takes a paste's files, unless it is text with a picture of itself", () => {
		expect(pastedFiles(clipboard([png, text]))).toEqual([png, text]);
		expect(pastedFiles(clipboard([png], "Cell A1"))).toEqual([]);
		expect(pastedFiles(clipboard([png], "  \n"))).toEqual([png]);
	});

	it("takes a drop's files and leaves its folders", () => {
		const item = (kind: string, file: File | null, isDirectory = false) => ({ kind, getAsFile: () => file, webkitGetAsEntry: () => ({ isDirectory }) });
		const items = [item("file", text), item("file", png, true), item("string", null)] as unknown as DataTransferItemList;
		expect(droppedFiles({ items })).toEqual({ files: [text], folders: true });
	});

	it("refuses empty and too large files", () => {
		expect(refusedFile({ name: "a.bin", size: MAX_FILE_BYTES }, [])).toBeNull();
		expect(refusedFile({ name: "a.bin", size: 0 }, [])).toContain("empty");
		expect(refusedFile({ name: "a.bin", size: MAX_FILE_BYTES + 1 }, [])).toContain("50 MB");
		expect(refusedFile({ name: "a.bin", size: 1 }, [{ size: MAX_FILE_BYTES }, { size: MAX_FILE_BYTES }])).toContain("100 MB");
	});

	it("keeps what was typed while a message was sent", () => {
		expect(unsentText("hello", "hello")).toBe("");
		expect(unsentText("hello\nand more", "hello")).toBe("and more");
		expect(unsentText("something else", "hello")).toBe("something else");
	});

	it("writes sizes for people", () => {
		expect([340, 12_288, 1_048_575, 3_565_158, MAX_FILE_BYTES].map(fileSize)).toEqual(["340 B", "12 KB", "1.0 MB", "3.4 MB", "50 MB"]);
	});

	it("keeps to the per-message limit", () => {
		expect(takeUpTo(0, [1, 2])).toEqual({ take: [1, 2], dropped: false });
		expect(takeUpTo(MAX_ATTACHMENTS - 1, [1, 2])).toEqual({ take: [1], dropped: true });
		expect(takeUpTo(MAX_ATTACHMENTS, [1])).toEqual({ take: [], dropped: true });
	});
});
