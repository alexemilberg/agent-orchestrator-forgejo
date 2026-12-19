import { describe, expect, it } from "vitest";
import { daemonOf, localId, qualify, splitQualified, validDaemonId } from "./daemon-ids";

describe("qualified ids", () => {
	it("puts the daemon in front and splits at the first colon", () => {
		expect(qualify("local", "orc-1")).toBe("local:orc-1");
		expect(splitQualified("srv:orc-1")).toEqual({ daemonId: "srv", id: "orc-1" });
		// A daemon's own id may itself hold a colon; daemon ids never do.
		expect(splitQualified("srv:a:b")).toEqual({ daemonId: "srv", id: "a:b" });
		expect(daemonOf("0b9c-uuid:orc")).toBe("0b9c-uuid");
		expect(localId("0b9c-uuid:orc")).toBe("orc");
	});

	it("reads an unqualified id as this computer's", () => {
		expect(splitQualified("orc-1")).toBeNull();
		expect(splitQualified(":orc")).toBeNull();
		expect(splitQualified("srv:")).toBeNull();
		expect(daemonOf("orc-1")).toBe("local");
		expect(localId("orc-1")).toBe("orc-1");
	});

	it("accepts only plain daemon ids", () => {
		expect(validDaemonId("local")).toBe(true);
		expect(validDaemonId("3f2a6c1e-8a4b-4c55-9d0e-2b7f1a9c3d10")).toBe(true);
		expect(validDaemonId("a:b")).toBe(false);
		expect(validDaemonId("")).toBe(false);
		expect(validDaemonId(7)).toBe(false);
	});
});
