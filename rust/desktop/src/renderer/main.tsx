import "./apply-initial-theme";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { windowRoute } from "../shared/chat-window";
import { App } from "./App";
import { DaemonsProvider } from "./hooks";
import { SettingsHost } from "./components/SettingsDialog";
import { ChatWindow } from "./ChatWindow";
import "./styles.css";

const root = document.getElementById("root");
if (!root) throw new Error("#root is missing");

// The main process names a chat in the query when it opens one in its own window.
const route = windowRoute(window.location.search);

createRoot(root).render(
	<StrictMode>
		<DaemonsProvider>
			{route.kind === "chat" ? <ChatWindow projectId={route.projectId} sessionId={route.sessionId} /> : <App />}
			<SettingsHost />
		</DaemonsProvider>
	</StrictMode>,
);
