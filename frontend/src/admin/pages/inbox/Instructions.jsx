import { useEffect, useState } from "react";
import { PvButton, PvField, PvTextarea, pvMessage } from "@/ui";
import { errorText } from "./inboxText";

// Your instructions for Pigeon at one level (every chat, or one chat): your
// own words on how it writes and what it does, read every time it works
// there. `value`: what the vault has · `onSave(text, options)`: takes the new
// words ("" clears them) · `saving`: while it does.
export default function Instructions({
	label = "Instructions",
	value,
	hint,
	placeholder,
	onSave,
	saving,
}) {
	const was = value ?? "";
	const [text, setText] = useState(was);
	useEffect(() => setText(was), [was]);
	const now = text.trim();
	return (
		<PvField label={label} hint={hint} as="div">
			<PvTextarea
				value={text}
				onChange={(e) => setText(e.target.value)}
				autoSize
				maxHeight={320}
				maxLength={2000}
				placeholder={placeholder}
				aria-label={label}
			/>
			{now !== was.trim() ? (
				<div className="inbox-instructions-actions">
					<PvButton size="sm" onClick={() => setText(was)} disabled={saving}>
						Undo
					</PvButton>
					<PvButton
						size="sm"
						variant="primary"
						loading={saving}
						onClick={() =>
							onSave(now, {
								onSuccess: () => pvMessage.success(now ? "Saved" : "Cleared"),
								onError: (e) => pvMessage.error(errorText(e)),
							})
						}
					>
						Save
					</PvButton>
				</div>
			) : null}
		</PvField>
	);
}
