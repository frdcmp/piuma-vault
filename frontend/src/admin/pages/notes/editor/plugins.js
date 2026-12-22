import { Plugin, PluginKey } from "@milkdown/kit/prose/state";
import { Decoration, DecorationSet } from "@milkdown/kit/prose/view";
import { $prose } from "@milkdown/kit/utils";
import { sourceKeeper } from "./keepSource";

// ── Changes ─────────────────────────────────────────────────────────────────

// `onChange(markdown)` whenever the note's text is no longer what it was, the
// untouched blocks as they were written. Opening a note never fires it.
export const makeChangePlugin = ({ markdown, onChange }) =>
	$prose(
		(ctx) =>
			new Plugin({
				key: new PluginKey("note-change"),
				view(view) {
					const original = view.state.doc;
					let write = null;
					let last = markdown;
					return {
						update(v, before) {
							if (v.state.doc === before.doc) return;
							write ??= sourceKeeper(ctx, markdown, original);
							const now = write(v.state.doc);
							if (now === last) return;
							last = now;
							onChange(now);
						},
					};
				},
			}),
	);

// ── What the caret asks for ─────────────────────────────────────────────────

const inCode = ($pos) =>
	$pos.parent.type.spec.code ||
	$pos.marks().some((m) => m.type.name === "inlineCode");

const inTable = ($pos) => {
	for (let d = $pos.depth; d > 0; d--) {
		if ($pos.node(d).type.name === "table") return true;
	}
	return false;
};

// `/word` at the start of a line or after a space, `[[some title` anywhere.
function triggerAt(state) {
	const { $from, empty } = state.selection;
	if (!empty || !$from.parent.isTextblock || inCode($from)) return null;
	const text = $from.parent.textBetween(0, $from.parentOffset, null, "\ufffc");
	const link = text.match(/\[\[([^[\]|\n]*)$/);
	const slash = !link && text.match(/(?:^|\s)\/([\p{L}\p{N}]*)$/u);
	const query = link?.[1] ?? slash?.[1];
	if (query === undefined) return null;
	return {
		kind: link ? "link" : "slash",
		query,
		from: $from.pos - query.length - (link ? 2 : 1),
		to: $from.pos,
	};
}

// Tells the page what to float over the note: `onMenu({ kind, query, from, to,
// x, top, bottom } | null)` for the "/" and "[[" menus, `onBar({ x, top,
// marks, table, text } | null)` for the bar on a selection or in a table.
// `onKey(event)` has the keys first while a menu is open; `onFiles(files)` gets
// the files pasted or dropped.
export const makeFloatPlugin = ({ onMenu, onBar, onKey, onFiles }) =>
	$prose(
		() =>
			new Plugin({
				key: new PluginKey("note-float"),
				props: {
					handleKeyDown: (_view, event) => onKey(event),
					handlePaste(_view, event) {
						const files = [...(event.clipboardData?.files ?? [])];
						// a table copied from a sheet comes with its picture: the text wins
						if (!files.length || event.clipboardData.getData("text/plain")) {
							return false;
						}
						onFiles(files);
						return true;
					},
					handleDrop(view, event) {
						const files = [...(event.dataTransfer?.files ?? [])];
						if (!files.length) return false;
						event.preventDefault();
						const at = view.posAtCoords({
							left: event.clientX,
							top: event.clientY,
						});
						if (at) {
							const near = view.state.selection.constructor.near;
							const { doc, tr } = view.state;
							if (near)
								view.dispatch(tr.setSelection(near(doc.resolve(at.pos))));
						}
						onFiles(files);
						return true;
					},
				},
				view(view) {
					// Escape closes a menu until the caret is somewhere else
					let shut = null;
					const report = () => {
						const { state } = view;
						const { selection } = state;
						const found = view.hasFocus() ? triggerAt(state) : null;
						if (shut !== null && found?.from !== shut) shut = null;
						if (found && shut === null) {
							const box = view.coordsAtPos(found.from);
							onMenu({
								...found,
								x: box.left,
								top: box.top,
								bottom: box.bottom,
								close: () => {
									shut = found.from;
									onMenu(null);
								},
							});
						} else onMenu(null);

						const { $from, from, to, empty } = selection;
						const table = inTable($from);
						const text = !empty && !selection.node && !inCode($from);
						if (!view.hasFocus() || (!text && !table) || (found && !shut)) {
							onBar(null);
							return;
						}
						const a = view.coordsAtPos(from);
						const b = view.coordsAtPos(to);
						const oneLine = Math.abs(a.top - b.top) < 4;
						const marks = [];
						state.doc.nodesBetween(from, Math.max(to, from + 1), (n) => {
							for (const m of n.marks) marks.push(m.type.name);
						});
						onBar({
							x: oneLine ? (a.left + b.right) / 2 : a.left,
							top: Math.min(a.top, b.top),
							bottom: Math.max(a.bottom, b.bottom),
							marks,
							table,
							text,
						});
					};
					const later = () =>
						requestAnimationFrame(() => {
							if (!view.isDestroyed) report();
						});
					window.addEventListener("scroll", report, true);
					view.dom.addEventListener("focus", later);
					view.dom.addEventListener("blur", later);
					return {
						update(v, before) {
							if (
								v.state.doc !== before.doc ||
								!v.state.selection.eq(before.selection)
							) {
								report();
							}
						},
						destroy() {
							window.removeEventListener("scroll", report, true);
							onMenu(null);
							onBar(null);
						},
					};
				},
			}),
	);

// ── Callouts and tasks ──────────────────────────────────────────────────────

const CALLOUT_RE = /^\[!(note|tip|important|warning|caution)\][ \t]*/i;

// `> [!note]` quotes drawn as boxes. Decorations only: the Markdown stays as it
// is, and the marker shows while the caret is in the box's first line.
const calloutDecos = (doc, selection) => {
	const decos = [];
	doc.descendants((node, pos) => {
		if (node.type.name !== "blockquote") return node.isBlock;
		const first = node.firstChild;
		const m = first?.isTextblock && first.textContent.match(CALLOUT_RE);
		if (!m) return true;
		const type = m[1].toLowerCase();
		decos.push(
			Decoration.node(pos, pos + node.nodeSize, {
				class: `callout callout--${type}`,
				"data-callout": type,
			}),
		);
		const start = pos + 2;
		// the line break after a marker alone on its line goes with it
		const { node: after, offset } = first.childAfter(m[0].length);
		const lineBreak =
			after?.type.name === "hardbreak" && offset === m[0].length ? 1 : 0;
		const editing =
			selection.from <= start + first.content.size && selection.to >= start;
		if (!editing) {
			decos.push(
				Decoration.inline(start, start + m[0].length + lineBreak, {
					class: "callout-marker",
				}),
			);
		}
		return true;
	});
	return DecorationSet.create(doc, decos);
};

const calloutKey = new PluginKey("note-callouts");
export const calloutPlugin = $prose(
	() =>
		new Plugin({
			key: calloutKey,
			state: {
				init: (_config, state) => calloutDecos(state.doc, state.selection),
				apply: (tr, old, _before, state) =>
					tr.docChanged || tr.selectionSet
						? calloutDecos(tr.doc, state.selection)
						: old,
			},
			props: {
				decorations: (state) => calloutKey.getState(state),
				// a press on a task's box ticks it
				handleDOMEvents: {
					mousedown(view, event) {
						const li = event.target?.closest?.('li[data-item-type="task"]');
						if (!li || event.button !== 0) return false;
						if (event.clientX > li.getBoundingClientRect().left) return false;
						const pos = view.posAtDOM(li, 0) - 1;
						const node = view.state.doc.nodeAt(pos);
						if (node?.type.name !== "list_item") return false;
						event.preventDefault();
						view.dispatch(
							view.state.tr.setNodeAttribute(
								pos,
								"checked",
								!node.attrs.checked,
							),
						);
						return true;
					},
				},
			},
		}),
);
