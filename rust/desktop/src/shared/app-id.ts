/**
 * orc's application id: the Windows installer's appId (forge.config.ts) and
 * the AppUserModelID main.ts declares. They must match, or Windows does not
 * tie the running app to its Start menu shortcut (taskbar grouping, pinning,
 * notifications). Distinct from the main Orchestrator app's.
 */
export const APP_ID = "dev.agent-orchestrator.orc";
