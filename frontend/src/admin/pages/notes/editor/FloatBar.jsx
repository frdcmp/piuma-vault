import {
	toggleEmphasisCommand,
	toggleInlineCodeCommand,
	toggleLinkCommand,
	toggleStrongCommand,
	wrapInHeadingCommand,
} from "@milkdown/kit/preset/commonmark";
import {
	addColAfterCommand,
	addRowAfterCommand,
	toggleStrikethroughCommand,
} from "@milkdown/kit/preset/gfm";
import { deleteColumn, deleteRow } from "@milkdown/kit/prose/tables";
import { useState } from "react";
import { createPortal } from "react-dom";
import { PvIconButton, PvInput } from "@/ui";
import "./float.css";

const MARKS = [
	{
		icon: "B",
		label: "Bold (Ctrl+B)",
		mark: "strong",
		key: toggleStrongCommand,
	},
	{
		icon: "I",
		label: "Italic (Ctrl+I)",
		mark: "emphasis",
		key: toggleEmphasisCommand,
	},
	{
		icon: "S",
		label: "Strikethrough",
		mark: "strike_through",
		key: toggleStrikethroughCommand,
	},
	{
		icon: "<>",
		label: "Code",
		mark: "inlineCode",
		key: toggleInlineCodeCommand,
	},
];

const TABLE = [
	{ icon: "+↓", label: "Add a row", key: addRowAfterCommand },
	{ icon: "+→", label: "Add a column", key: addColAfterCommand },
	{ icon: "×↓", label: "Delete the row", run: deleteRow },
	{ icon: "×→", label: "Delete the column", run: deleteColumn },
];

// The bar over a selection (bold, a link, a heading) and in a table (its rows
// and columns). `call(command, payload)` runs a Milkdown command, `apply(fn)` a
// ProseMirror one.
export default function FloatBar({ bar, call, apply, linking, setLinking }) {
	const [href, setHref] = useState("");
	const hold = (e) => e.preventDefault(); // the selection stays

	const link = () => {
		if (bar.marks.includes("link")) call(toggleLinkCommand);
		else {
			setHref("");
			setLinking(true);
		}
	};
	const addLink = () => {
		const url = href.trim();
		setLinking(false);
		if (!url) return;
		const whole = /^([a-z][a-z0-9+.-]*:|\/|#)/i.test(url)
			? url
			: `https://${url}`;
		call(toggleLinkCommand, { href: whole });
	};

	const below = bar.top < 110;
	return createPortal(
		<div
			className={`note-bar${below ? " is-below" : ""}`}
			role="toolbar"
			aria-label="Format"
			style={{
				left: Math.max(150, Math.min(bar.x, window.innerWidth - 150)),
				top: below ? bar.bottom + 8 : bar.top - 8,
			}}
		>
			{linking ? (
				<PvInput
					size="sm"
					autoFocus
					value={href}
					placeholder="Paste a link, Enter"
					onChange={(e) => setHref(e.target.value)}
					onKeyDown={(e) => {
						if (e.key === "Enter") addLink();
						if (e.key === "Escape") setLinking(false);
					}}
					onBlur={() => setLinking(false)}
				/>
			) : (
				<>
					{bar.text &&
						MARKS.map((m) => (
							<PvIconButton
								key={m.label}
								size="sm"
								variant="ghost"
								icon={m.icon}
								label={m.label}
								active={bar.marks.includes(m.mark)}
								onMouseDown={hold}
								onClick={() => call(m.key)}
							/>
						))}
					{bar.text && (
						<PvIconButton
							size="sm"
							variant="ghost"
							icon="🔗"
							label="Link"
							active={bar.marks.includes("link")}
							onMouseDown={hold}
							onClick={link}
						/>
					)}
					{bar.text && !bar.table && (
						<PvIconButton
							size="sm"
							variant="ghost"
							icon="H"
							label="Heading"
							onMouseDown={hold}
							onClick={() => call(wrapInHeadingCommand, 2)}
						/>
					)}
					{bar.table &&
						TABLE.map((t) => (
							<PvIconButton
								key={t.label}
								size="sm"
								variant="ghost"
								icon={t.icon}
								label={t.label}
								onMouseDown={hold}
								onClick={() => (t.run ? apply(t.run) : call(t.key))}
							/>
						))}
				</>
			)}
		</div>,
		document.body,
	);
}
