import { useEffect, useState } from "react";
import { Switch } from "@/components/ui/switch";
import type { NotificationSettings } from "../../shared/notifications";
import { getBridge } from "../bridge";
import { SettingsGroup, SettingsRow } from "./SettingsDialog";

/** Settings → Notifications. The main process keeps the choices: it shows the notifications. */
export function NotificationsSection() {
	const [settings, setSettings] = useState<NotificationSettings | null>(null);
	const [error, setError] = useState<string | null>(null);
	useEffect(() => {
		let live = true;
		void getBridge()
			.getNotificationSettings()
			.then((loaded) => {
				if (live) setSettings(loaded);
			});
		return () => {
			live = false;
		};
	}, []);

	const change = async (key: keyof NotificationSettings, on: boolean) => {
		const put = (value: boolean) => setSettings((current) => current && { ...current, [key]: value });
		put(on);
		setError(null);
		try {
			await getBridge().updateNotificationSettings({ [key]: on });
		} catch {
			put(!on);
			setError("Could not save this choice.");
		}
	};

	return (
		<>
			<SettingsGroup title="When orc is not focused">
				<SettingsRow label="Needs you" description="A chat asks for approval or has a question.">
					<Switch
						aria-label="Notify when a chat needs you"
						disabled={!settings}
						checked={settings?.needsInput ?? false}
						onCheckedChange={(on) => void change("needsInput", on)}
					/>
				</SettingsRow>
				<SettingsRow label="Finished" description="A chat finishes its work, or fails.">
					<Switch
						aria-label="Notify when a chat finishes"
						disabled={!settings}
						checked={settings?.finished ?? false}
						onCheckedChange={(on) => void change("finished", on)}
					/>
				</SettingsRow>
			</SettingsGroup>
			{error ? (
				<p role="alert" className="-mt-3 px-(--settings-row-inset) text-control text-error">
					{error}
				</p>
			) : null}
		</>
	);
}
