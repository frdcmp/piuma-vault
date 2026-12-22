// A note's headings: what "On this page" lists, and where a search's hit or a
// `/notes/<id>#anchor` link lands. The slug is the backend's (notes/text.rs).

export const slug = (text) =>
	text
		.trim()
		.toLowerCase()
		.replace(/[^\p{L}\p{N}]+/gu, "-")
		.replace(/^-+|-+$/g, "");

// A heading's words as they read: `**Bold** and [a link](url)` → `Bold and a link`.
const plain = (h) =>
	h
		.replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
		.replace(/\[\[(?:[^\]|]*\|)?([^\]]*)\]\]/g, "$1")
		.replace(/[*`~\\]/g, "")
		.trim();

// `[{ level, text, slug, n }]`; `n` is its place among the page's headings.
export function headingsOf(markdown) {
	const out = [];
	let fence = null;
	for (const line of (markdown || "").split("\n")) {
		const f = line.match(/^\s*(`{3,}|~{3,})/)?.[1];
		if (f) {
			if (!fence) fence = f;
			else if (f[0] === fence[0] && f.length >= fence.length) fence = null;
			continue;
		}
		if (fence) continue;
		const m = line.match(/^ {0,3}(#{1,6})[ \t]+(.*?)[ \t]*#*[ \t]*$/);
		const text = m && plain(m[2]);
		if (text) {
			out.push({ level: m[1].length, text, slug: slug(text), n: out.length });
		}
	}
	return out;
}

// The heading's element in an open note, by its slug; null when there is none.
export const headingElement = (root, anchor) =>
	[...(root?.querySelectorAll("h1, h2, h3, h4, h5, h6") ?? [])].find(
		(el) => slug(plain(el.textContent)) === anchor,
	) ?? null;
