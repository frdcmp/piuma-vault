import { liftListItem } from "@milkdown/kit/prose/schema-list";
import { TextSelection } from "@milkdown/kit/prose/state";

// What "/" offers. `make(nodes, content)` is the block that takes the line's
// place, holding the text the line had.
const para = (n, content) => n.paragraph.create(null, content);
const list = (type, attrs) => (n, content) =>
	n[type].create(null, n.list_item.create(attrs, para(n, content)));
const callout = (type) => (n, content) => {
	const text = n.paragraph.schema.text(`[!${type}] `);
	return n.blockquote.create(
		null,
		n.paragraph.create(null, [text, ...content]),
	);
};

export const BLOCKS = [
	{ label: "Text", glyph: "¶", words: "paragraph plain", make: para },
	...[1, 2, 3].map((level) => ({
		label: `Heading ${level}`,
		glyph: `H${level}`,
		words: `title h${level}`,
		make: (n, content) => n.heading.create({ level }, content),
	})),
	{ label: "List", glyph: "•", words: "bullet", make: list("bullet_list") },
	{
		label: "Numbered list",
		glyph: "1.",
		words: "ordered",
		make: list("ordered_list", { label: "1.", listType: "ordered" }),
	},
	{
		label: "To-do",
		glyph: "☐",
		words: "task check checkbox todo",
		make: list("bullet_list", { checked: false }),
	},
	{
		label: "Quote",
		glyph: "❝",
		words: "blockquote",
		make: (n, content) => n.blockquote.create(null, para(n, content)),
	},
	{
		label: "Note",
		glyph: "i",
		words: "callout info box",
		make: callout("note"),
	},
	{ label: "Tip", glyph: "✓", words: "callout box", make: callout("tip") },
	{
		label: "Warning",
		glyph: "!",
		words: "callout caution box",
		make: callout("warning"),
	},
	{
		label: "Table",
		glyph: "▦",
		words: "grid rows columns",
		make: (n) => {
			const cells = (type) =>
				Array.from({ length: 3 }, () => n[type].createAndFill());
			return n.table.create(null, [
				n.table_header_row.create(null, cells("table_header")),
				n.table_row.create(null, cells("table_cell")),
				n.table_row.create(null, cells("table_cell")),
			]);
		},
	},
	{
		label: "Code",
		glyph: "</>",
		words: "block pre",
		make: (n) => n.code_block.create(),
	},
	{
		label: "Diagram",
		glyph: "◇",
		words: "mermaid chart flow",
		make: (n) => n.code_block.create({ language: "mermaid" }),
	},
	{
		label: "Divider",
		glyph: "—",
		words: "line rule hr",
		make: (n) => [n.hr.create(), n.paragraph.create()],
	},
];

export const matchBlocks = (query) => {
	const q = query.toLowerCase();
	return BLOCKS.filter((b) =>
		`${b.label} ${b.words}`
			.toLowerCase()
			.split(" ")
			.some((w) => w.startsWith(q)),
	);
};

// Puts a block where the "/…" was typed, the caret in it.
export function insertBlock(view, { from, to }, block) {
	view.dispatch(view.state.tr.delete(from, to));

	// On a list's item: a to-do ticks that item, anything else leaves the list
	// (an item can't start with a table or a quote).
	const { list_item } = view.state.schema.nodes;
	const itemAt = () => {
		const { $from } = view.state.selection;
		return $from.depth > 1 &&
			$from.node(-1).type === list_item &&
			$from.index(-1) === 0
			? $from.before(-1)
			: null;
	};
	if (itemAt() !== null && block.label === "To-do") {
		view.dispatch(view.state.tr.setNodeAttribute(itemAt(), "checked", false));
		view.focus();
		return;
	}
	while (itemAt() !== null) {
		if (!liftListItem(list_item)(view.state, view.dispatch)) break;
	}

	const { state } = view;
	const { $from } = state.selection;
	const content = [];
	$from.parent.forEach((n) => {
		content.push(n);
	});
	const made = [block.make(state.schema.nodes, content)].flat();
	const start = $from.before();
	const index = $from.index(-1);
	view.focus();
	// a block that can't be there (a table in a table)
	if (
		!made.every((n) => $from.node(-1).canReplaceWith(index, index + 1, n.type))
	) {
		return;
	}
	const tr = state.tr.replaceWith(start, $from.after(), made);
	const caretIn = start + (made.length > 1 ? made[0].nodeSize : 0) + 1;
	const first = TextSelection.near(tr.doc.resolve(caretIn));
	// after the text the line had, or a callout's marker
	tr.setSelection(
		block.label === "Table"
			? first
			: TextSelection.create(tr.doc, first.$from.end()),
	);
	view.dispatch(tr.scrollIntoView());
}

export function insertLink(view, { from, to }, title) {
	const { state } = view;
	const after = state.doc.textBetween(
		to,
		Math.min(to + 2, state.doc.resolve(to).end()),
	);
	const link = `[[${title}]]`;
	const tr = state.tr.insertText(link, from, after === "]]" ? to + 2 : to);
	tr.setSelection(TextSelection.create(tr.doc, from + link.length));
	view.dispatch(tr.scrollIntoView());
	view.focus();
}
