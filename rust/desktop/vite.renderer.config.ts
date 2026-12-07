import path from "node:path";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// The renderer imports the main app's design tokens
// (frontend/src/styles/tokens.css) rather than copying them, so both apps
// stay on one palette and type scale. Vite must be allowed to read there.
const repoRoot = path.resolve(__dirname, "../..");

// A strict Content-Security-Policy for built pages. Dev is left without one:
// Vite's React refresh preamble is an inline script.
const CSP = [
	"default-src 'self'",
	"script-src 'self'",
	"style-src 'self' 'unsafe-inline'",
	"font-src 'self' data:",
	"img-src 'self' data:",
	"connect-src 'self'",
	"object-src 'none'",
	"base-uri 'none'",
	"form-action 'none'",
].join("; ");

function contentSecurityPolicy(): Plugin {
	return {
		name: "aors-csp",
		apply: "build",
		transformIndexHtml: () => [
			{ tag: "meta", attrs: { "http-equiv": "Content-Security-Policy", content: CSP }, injectTo: "head-prepend" },
		],
	};
}

export default defineConfig({
	plugins: [react(), tailwindcss(), contentSecurityPolicy()],
	resolve: {
		alias: { "@": path.resolve(__dirname, "src/renderer") },
	},
	server: {
		fs: { allow: [repoRoot] },
	},
});
