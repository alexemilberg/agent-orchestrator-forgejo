import type { OrcBridge } from "../shared/bridge";

declare global {
	interface Window {
		/** Set by the preload script; absent in a plain browser. */
		orc?: OrcBridge;
	}
}

export {};
