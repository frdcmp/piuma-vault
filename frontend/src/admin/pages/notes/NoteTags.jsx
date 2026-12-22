import { useEffect, useRef, useState } from "react";
import { PvIconButton, PvInput, PvTag } from "@/ui";

// A note's tags under its title: × takes one off, + adds one.
export default function NoteTags({ tags, onChange }) {
	const [adding, setAdding] = useState(false);
	const [value, setValue] = useState("");
	const inputRef = useRef(null);

	useEffect(() => {
		if (adding) inputRef.current?.focus();
	}, [adding]);

	const add = () => {
		// as the backend writes them: lowercase, hyphens for spaces
		const tag = value.trim().toLowerCase().replace(/\s+/g, "-").slice(0, 50);
		if (tag && !tags.includes(tag)) onChange([...tags, tag]);
		setValue("");
		setAdding(false);
	};

	return (
		<span className="note-tags">
			{tags.map((t) => (
				<PvTag
					key={t}
					onRemove={() => onChange(tags.filter((x) => x !== t))}
					removeLabel={`Remove tag ${t}`}
				>
					{t}
				</PvTag>
			))}
			{adding ? (
				<PvInput
					ref={inputRef}
					size="sm"
					className="note-tag-input"
					value={value}
					onChange={(e) => setValue(e.target.value)}
					onKeyDown={(e) => {
						if (e.key === "Enter") add();
						if (e.key === "Escape") {
							setValue("");
							setAdding(false);
						}
					}}
					onBlur={add}
					placeholder="tag"
				/>
			) : (
				<PvIconButton
					size="sm"
					variant="ghost"
					icon="+"
					label="Add a tag"
					onClick={() => setAdding(true)}
				/>
			)}
		</span>
	);
}
