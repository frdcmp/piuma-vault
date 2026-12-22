import { parserCtx, remarkCtx, serializerCtx } from "@milkdown/kit/core";

// Writing a note back as it was, but for what was edited.
//
// Milkdown writes the whole document its own way (bullets, blank lines, escaped
// characters), so changing one word would rewrite the note, and its history
// with it. Here each top-level block remembers the Markdown it came from: one
// that wasn't touched goes back byte for byte, with the blank lines around it,
// and only the edited ones are written by Milkdown. In a list, the same goes for
// its items.

// Keeps a list's lines together as they were: Milkdown keeps `spread` as the
// words "true" and "false", which both read as true when it's written.
export const joinLists = (left, right, parent) => {
	if (typeof parent.spread === "string") {
		parent.spread = parent.spread === "true";
	}
	const nested = parent.type === "listItem" && right.type === "list";
	return nested && left.type === "paragraph" ? 0 : undefined;
};

const isEmptyParagraph = (node) =>
	node.type.name === "paragraph" && node.childCount === 0;

const childrenOf = (doc) => {
	const out = [];
	doc.forEach((n) => {
		out.push(n);
	});
	return out;
};

// `[{ source, before, nodes, heading }]` for the Markdown's blocks, `before`
// being what's between the block before and this one. A block that draws nothing
// (a link's definition) is part of the `before` that follows, or the `tail`.
// null when the blocks don't line up with the document's nodes.
function readBlocks(ctx, markdown, doc) {
	const parse = ctx.get(parserCtx);
	const nodes = childrenOf(doc);
	while (nodes.length && isEmptyParagraph(nodes.at(-1))) nodes.pop();
	const blocks = [];
	const silent = [];
	let end = 0;
	let at = 0;
	for (const child of ctx.get(remarkCtx).parse(markdown).children) {
		let start = child.position.start.offset;
		while (start > end && /[ \t]/.test(markdown[start - 1])) start -= 1;
		const stop = child.position.end.offset;
		const source = markdown.slice(start, stop);
		const count = child.type === "definition" ? 0 : parse(source).childCount;
		if (!count) {
			silent.push(source);
			continue;
		}
		blocks.push({
			index: blocks.length,
			source,
			before: markdown.slice(end, start),
			nodes: nodes.slice(at, at + count),
			type: child.type,
			list: count === 1 && listOf(child, nodes[at], markdown),
		});
		at += count;
		end = stop;
	}
	return at === nodes.length
		? { blocks, silent, tail: markdown.slice(end) }
		: null;
}

// A list's items as they were written: `{ mark, gap, items: [{ node, source,
// before }] }`, `mark` its bullet or what follows its numbers.
function listOf(child, node, markdown) {
	if (child.type !== "list" || child.children.length !== node.childCount) {
		return null;
	}
	const items = child.children.map((item, i) => ({
		node: node.child(i),
		source: markdown.slice(
			item.position.start.offset,
			item.position.end.offset,
		),
		before: i
			? markdown.slice(
					child.children[i - 1].position.end.offset,
					item.position.start.offset,
				)
			: "",
	}));
	// an indented list's lines don't stand on their own
	if (items.some((i) => i.before.includes(" ") || i.before.includes("\t"))) {
		return null;
	}
	const mark = items[0].source.match(/^(?:\d+([.)])|([*+-]))/);
	return mark && { mark: mark[1] ?? mark[2], gap: items[1]?.before, items };
}

function writeList(ctx, schema, node, { mark, gap, items }) {
	const first = node.attrs.order ?? 1;
	let out = "";
	let last = null;
	childrenOf(node).forEach((n, i) => {
		const old = items.find((o) => o.node === n || o.node.eq(n));
		const text =
			old?.source ??
			serialize(ctx, schema, [node.type.create(node.attrs, n)]).replace(
				/^(?:\d+[.)]|[*+-])/,
				node.type.name === "ordered_list" ? `${first + i}${mark}` : mark,
			);
		if (i) {
			const follows = old && last && items.indexOf(old) === last + 1;
			out += follows ? old.before : (gap ?? "\n");
		}
		out += text;
		last = old ? items.indexOf(old) : null;
	});
	return out;
}

function serialize(ctx, schema, nodes) {
	const text = ctx
		.get(serializerCtx)(schema.topNodeType.create(null, nodes))
		// `> [!note]` is a callout, not a bracket to escape
		.replace(/^((?:> ?)+)\\\[!(\w+)\\?\]/gm, "$1[!$2]")
		.trim();
	// Milkdown writes an empty paragraph as `<br />`; an empty line is enough
	const inCode = nodes.some((n) => n.textContent.includes("<br />"));
	return inCode
		? text
		: text
				.replace(/<br \/>(?= *\|)/g, "      ")
				.replace(/[ \t]*<br \/>$/gm, "")
				.replace(/\n{3,}/g, "\n\n");
}

// `write(doc)` for the note opened with `markdown` as `original`.
export function sourceKeeper(ctx, markdown, original) {
	const { schema } = original.type;
	const all = (doc) =>
		serialize(
			ctx,
			schema,
			childrenOf(doc).filter((n) => !isEmptyParagraph(n)),
		);

	const read = readBlocks(ctx, markdown, original);
	if (!read) {
		// not line by line: as it was until something is really edited
		const before = all(original);
		return (doc) => {
			const now = all(doc);
			return now === before ? markdown : now;
		};
	}

	const { blocks, silent, tail } = read;
	const owner = new Map();
	for (const b of blocks) owner.set(b.nodes[0], b);
	const single = blocks.filter((b) => b.nodes.length === 1);

	return (doc) => {
		const nodes = childrenOf(doc);
		const pieces = [];
		let edited = [];
		const flush = () => {
			const text = edited.length ? serialize(ctx, schema, edited) : "";
			if (text) {
				pieces.push({
					text,
					paragraph: edited.at(-1).type.name === "paragraph",
				});
			}
			edited = [];
		};
		for (let i = 0; i < nodes.length; i++) {
			let block = owner.get(nodes[i]);
			if (block?.nodes.some((n, k) => nodes[i + k] !== n)) block = null;
			// the same block made again (an undo)
			block ??= single.find((b) => b.nodes[0].eq(nodes[i]));
			if (block) {
				flush();
				pieces.push({ text: block.source, block });
				i += block.nodes.length - 1;
				continue;
			}
			if (isEmptyParagraph(nodes[i])) continue;
			const was = blocks.find(
				(b) =>
					b.list &&
					b.nodes[0].type === nodes[i].type &&
					b.list.items.some((o) => childrenOf(nodes[i]).includes(o.node)),
			);
			if (was) {
				flush();
				pieces.push({ text: writeList(ctx, schema, nodes[i], was.list) });
			} else edited.push(nodes[i]);
		}
		flush();
		if (!pieces.length) return "";

		// the blank lines as they were, where they still part the two blocks
		const between = (a, b) => {
			if (a.block && b.block?.index === a.block.index + 1) {
				return b.block.before;
			}
			const gap = a.block ? blocks[a.block.index + 1]?.before : b.block?.before;
			// a list needs no blank line after a paragraph
			const paragraph = a.block ? a.block.type === "paragraph" : a.paragraph;
			const enough =
				gap &&
				!gap.trim() &&
				(/\n[ \t]*\n/.test(gap) ||
					a.block?.type === "heading" ||
					(paragraph && /^(?:[*+-]|1[.)]) /.test(b.text)));
			return enough ? gap : "\n\n";
		};
		let out = pieces[0].block?.index === 0 ? pieces[0].block.before : "";
		pieces.forEach((p, i) => {
			if (i) out += between(pieces[i - 1], p);
			out += p.text;
		});
		const last = pieces.at(-1).block;
		if (last && last.index === blocks.length - 1) out += tail;
		else out += tail.trim() ? "" : tail;
		// a definition other blocks may still need
		for (const s of silent) if (!out.includes(s)) out += `\n\n${s}`;
		if (markdown.endsWith("\n") && !out.endsWith("\n")) out += "\n";
		return out;
	};
}
