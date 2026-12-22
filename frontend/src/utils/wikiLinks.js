// Links between notes: `[[Title]]` opens the note with that title,
// `[[Title|label]]` does the same and shows `label`.
//
// A title holds no `[`, `]`, `|` or line break; a label no `[`, `]` or line
// break. Code spans/fences are the caller's to skip (they are parsed nodes by
// the time this runs).

const WIKI_LINK_RE = /\[\[([^[\]|\n]+)(?:\|([^[\]\n]+))?\]\]/g;

// The cache key of a title: the backend matches titles whole, ignoring case and
// surrounding spaces, so `[[Recipes]]` and `[[ recipes ]]` are the same link.
export const wikiLinkKey = (title) => title.trim().toLowerCase();

// Split a run of plain text into text and link parts. A link part carries its
// `raw` source, the `title`, the `label` (null without one) and their offsets
// inside `raw`: `[[` + title + `|` + label + `]]`.
export function splitWikiLinks(text) {
	if (typeof text !== "string" || !text.includes("[[")) {
		return [{ type: "text", value: text ?? "" }];
	}
	const out = [];
	let last = 0;
	for (const m of text.matchAll(WIKI_LINK_RE)) {
		const title = m[1].trim();
		if (!title) continue;
		if (m.index > last) {
			out.push({ type: "text", value: text.slice(last, m.index) });
		}
		out.push({
			type: "link",
			raw: m[0],
			inner: m[0].slice(2, -2),
			title,
			label: m[2]?.trim() || null,
			// Where the shown text sits inside `raw`: the label, else the title.
			shownStart: m[2] === undefined ? 2 : 2 + m[1].length + 1,
			shownEnd: m[0].length - 2,
		});
		last = m.index + m[0].length;
	}
	if (last === 0) return [{ type: "text", value: text }];
	if (last < text.length) out.push({ type: "text", value: text.slice(last) });
	return out;
}

// ── Milkdown serializer ──────────────────────────────────────────────────
//
// Milkdown writes text through mdast-util-to-markdown, which escapes every `[`
// in prose, so a note saved from the editor would turn `[[Title]]` into
// `\[\[Title]]`. This replaces Milkdown's `text` handler (same shortcut, same
// `encode: []`) and writes a link's brackets as they are. What sits between
// them is written as typed too, unless it holds a character markdown would
// read as markup (it is escaped then, exactly as Milkdown would have); inside
// a table cell the `|` is escaped, as GFM tables need.
//
// The text around a link is escaped as usual, told what touches it: `]]`
// after a link stops a `(` from making it a link destination. Text ending in
// `!` right before a link is not told about the `[`: `![[…]]` can't be an image
// (a label holds no brackets), so the `!` needs no backslash.
const MARKUP_RE = /[*`\\<&~]|(^|[^\p{L}\p{N}])_|_([^\p{L}\p{N}]|$)/u;

export function serializeTextKeepingWikiLinks(node, _parent, state, info) {
	const value = node.value;
	if (/^[^*_\\]*\s+$/.test(value)) return value;
	const parts = splitWikiLinks(value);
	const safe = (input, before, after) =>
		state.safe(input, { ...info, before, after, encode: [] });
	if (parts.length === 1 && parts[0].type === "text") {
		return safe(value, info.before, info.after);
	}

	const inTable = state.stack.includes("tableCell");
	let out = "";
	parts.forEach((part, i) => {
		const before = i === 0 ? info.before : out.slice(-1);
		const next = parts[i + 1];
		if (part.type === "text") {
			const after = !next ? info.after : part.value.endsWith("!") ? "" : "[";
			out += safe(part.value, before, after);
			return;
		}
		let inner = part.inner;
		if (MARKUP_RE.test(inner)) inner = safe(inner, "[", "]");
		else if (inTable) inner = inner.replaceAll("|", "\\|");
		out += `[[${inner}]]`;
	});
	return out;
}

// ── react-markdown ───────────────────────────────────────────────────────

// mdast node types whose text is never a link.
const SKIP_TYPES = new Set([
	"code",
	"inlineCode",
	"html",
	"yaml",
	"toml",
	"math",
	"inlineMath",
]);

function rewriteText(node, toText) {
	if (!node || !Array.isArray(node.children) || SKIP_TYPES.has(node.type)) {
		return;
	}
	for (const child of node.children) {
		if (child.type === "text" && typeof child.value === "string") {
			child.value = splitWikiLinks(child.value)
				.map((p) => (p.type === "link" ? toText(p) : p.value))
				.join("");
		} else {
			rewriteText(child, toText);
		}
	}
}

// remark plugin for public pages: `[[Title|label]]` becomes the plain text
// `label` (or `Title`), never a link, so a shared note reveals nothing about
// the private notes it names.
export function remarkWikiLinksAsText() {
	return (tree) => rewriteText(tree, (p) => p.label || p.title);
}
