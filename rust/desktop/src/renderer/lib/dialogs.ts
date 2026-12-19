/**
 * Whether a modal dialog is already open (Settings, a chat's Done or Archive confirmation, the palette).
 * Keyboard shortcuts that open a dialog of their own wait until it closes,
 * so two dialogs never stack and fight over focus and Escape.
 */
export function anotherDialogOpen(except?: Element | null): boolean {
	for (const el of document.querySelectorAll('[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"]')) {
		if (el !== except) return true;
	}
	return false;
}
