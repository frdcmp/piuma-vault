import {
	useEffect,
	useImperativeHandle,
	useMemo,
	useRef,
	useState,
} from "react";
import { createPortal } from "react-dom";
import { useNotes, useSearchNotes } from "../../../../queries";
import { matchBlocks } from "./blocks";
import "./float.css";

// A title holding these can't be written as [[Title]].
const LINKABLE = /^[^[\]|\n]+$/;

function useLinkChoices(query, on) {
	const q = query.trim();
	const { notes } = useSearchNotes(on ? q : "");
	const { data: recent } = useNotes({ limit: 8 }, { enabled: on && !q });
	return useMemo(() => {
		if (!on) return [];
		const rows = (q ? notes : (recent?.data ?? [])).filter((n) =>
			LINKABLE.test(n.title),
		);
		const choices = rows.map((n) => ({
			key: n.id,
			glyph: "▸",
			label: n.title,
			side: n.folder === "/" ? "" : n.folder,
			title: n.title.trim(),
		}));
		const there = rows.some(
			(n) => n.title.trim().toLowerCase() === q.toLowerCase(),
		);
		if (q && !there) {
			choices.push({
				key: "new",
				glyph: "+",
				label: q,
				side: "not written yet",
				title: q,
			});
		}
		return choices;
	}, [on, q, notes, recent]);
}

// The menu under the caret: blocks after "/", notes after "[[". The keys reach
// it from the editor, which keeps the focus.
export default function FloatMenu({ menu, onBlock, onLink, ref }) {
	const isLink = menu.kind === "link";
	const links = useLinkChoices(menu.query, isLink);
	const items = useMemo(
		() =>
			isLink
				? links
				: matchBlocks(menu.query).map((b) => ({
						...b,
						key: b.label,
						block: b,
					})),
		[isLink, links, menu.query],
	);
	const [index, setIndex] = useState(0);
	const at = Math.min(index, Math.max(0, items.length - 1));
	const listRef = useRef(null);

	// biome-ignore lint/correctness/useExhaustiveDependencies: a new query starts from the top
	useEffect(() => setIndex(0), [menu.query]);
	// biome-ignore lint/correctness/useExhaustiveDependencies: scrolls when the row moves
	useEffect(() => {
		listRef.current
			?.querySelector(".is-active")
			?.scrollIntoView({ block: "nearest" });
	}, [at]);

	const pick = (item) => {
		if (item.block) onBlock(menu, item.block);
		else onLink(menu, item.title);
	};

	useImperativeHandle(ref, () => ({
		onKey(e) {
			if (e.isComposing) return false;
			if (e.key === "Escape") {
				menu.close();
				return true;
			}
			if (!items.length) return false;
			if (e.key === "ArrowDown") setIndex((at + 1) % items.length);
			else if (e.key === "ArrowUp") {
				setIndex((at - 1 + items.length) % items.length);
			} else if (e.key === "Enter" || e.key === "Tab") pick(items[at]);
			else return false;
			return true;
		},
	}));

	if (!items.length) return null;
	const above = menu.bottom + 320 > window.innerHeight;
	return createPortal(
		<div
			ref={listRef}
			className="note-float"
			role="listbox"
			aria-label={isLink ? "Notes" : "Blocks"}
			style={{
				left: Math.min(menu.x, window.innerWidth - 336),
				...(above
					? { bottom: window.innerHeight - menu.top + 6 }
					: { top: menu.bottom + 6 }),
			}}
		>
			{items.map((item, i) => (
				<button
					key={item.key}
					type="button"
					role="option"
					aria-selected={i === at}
					className={`note-float-row${i === at ? " is-active" : ""}`}
					onMouseMove={() => setIndex(i)}
					onMouseDown={(e) => {
						e.preventDefault();
						pick(item);
					}}
				>
					<span className="note-float-glyph">{item.glyph}</span>
					<span className="note-float-label">{item.label}</span>
					{item.side && <span className="note-float-side">{item.side}</span>}
				</button>
			))}
		</div>,
		document.body,
	);
}
