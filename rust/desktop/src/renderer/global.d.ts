import type { AorsBridge } from "../shared/bridge";

declare global {
	interface Window {
		/** Set by the preload script; absent in a plain browser. */
		aors?: AorsBridge;
	}
}

export {};
