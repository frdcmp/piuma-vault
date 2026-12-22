import {
	commandsCtx,
	defaultValueCtx,
	Editor,
	editorViewCtx,
	editorViewOptionsCtx,
	parserCtx,
	remarkStringifyOptionsCtx,
	rootCtx,
} from "@milkdown/kit/core";
import { clipboard } from "@milkdown/kit/plugin/clipboard";
import { cursor, dropCursorConfig } from "@milkdown/kit/plugin/cursor";
import { history } from "@milkdown/kit/plugin/history";
import { trailing } from "@milkdown/kit/plugin/trailing";
import {
	codeBlockSchema,
	commonmark,
	imageSchema,
} from "@milkdown/kit/preset/commonmark";
import { gfm, remarkGFMPlugin } from "@milkdown/kit/preset/gfm";
import { Plugin, PluginKey, TextSelection } from "@milkdown/kit/prose/state";
import { Decoration, DecorationSet } from "@milkdown/kit/prose/view";
import "@milkdown/kit/prose/view/style/prosemirror.css";
import { $prose, $view } from "@milkdown/kit/utils";
import { Milkdown, MilkdownProvider, useEditor } from "@milkdown/react";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useFetchNoteLink, useResolveNoteLinks } from "../../../queries";
import {
	attachmentMeta,
	isAttachmentUrl,
	stripQueryWidth,
	widthFromUrl,
	withWidth,
} from "../../../utils/attachments";
import { splitInlineTags } from "../../../utils/inlineTags";
import { renderMermaid } from "../../../utils/mermaid";
import { tagColor } from "../../../utils/tagColor";
import {
	serializeTextKeepingWikiLinks,
	splitWikiLinks,
	wikiLinkKey,
} from "../../../utils/wikiLinks";
import { insertBlock, insertLink } from "./editor/blocks";
import FloatBar from "./editor/FloatBar";
import FloatMenu from "./editor/FloatMenu";
import { joinLists } from "./editor/keepSource";
import {
	calloutPlugin,
	makeChangePlugin,
	makeFloatPlugin,
} from "./editor/plugins";
import "./MilkdownEditorComp.css";

const searchPluginKey = new PluginKey("search-plugin");

const searchHighlightPlugin = $prose(() => {
	return new Plugin({
		key: searchPluginKey,
		state: {
			init() {
				return {
					query: "",
					decos: DecorationSet.empty,
					matches: [],
					activeIndex: -1,
				};
			},
			apply(tr, old) {
				let query = old.query;
				let activeIndex = old.activeIndex;

				const meta = tr.getMeta(searchPluginKey);
				let forceUpdate = false;

				if (meta !== undefined) {
					if (typeof meta === "string") {
						query = meta;
						activeIndex = -1;
						forceUpdate = true;
					} else if (meta.action === "next") {
						activeIndex =
							old.matches.length > 0
								? (old.activeIndex + 1) % old.matches.length
								: -1;
						forceUpdate = true;
					} else if (meta.action === "prev") {
						activeIndex =
							old.matches.length > 0
								? (old.activeIndex - 1 + old.matches.length) %
									old.matches.length
								: -1;
						forceUpdate = true;
					}
				}

				if (!tr.docChanged && !forceUpdate) {
					return {
						query,
						activeIndex,
						matches: old.matches.map((m) => ({
							from: tr.mapping.map(m.from),
							to: tr.mapping.map(m.to),
						})),
						decos: old.decos.map(tr.mapping, tr.doc),
					};
				}

				const matches = [];
				if (query && query.trim().length > 0) {
					const regex = new RegExp(
						query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"),
						"gi",
					);
					tr.doc.descendants((node, pos) => {
						if (node.isText) {
							for (const match of node.text.matchAll(regex)) {
								matches.push({
									from: pos + match.index,
									to: pos + match.index + match[0].length,
								});
							}
						}
					});
				}

				if (matches.length > 0 && activeIndex === -1) {
					activeIndex = 0;
				} else if (matches.length === 0) {
					activeIndex = -1;
				} else if (activeIndex >= matches.length) {
					activeIndex = matches.length - 1;
				}

				const decos = matches.map((m, i) =>
					Decoration.inline(m.from, m.to, {
						class:
							i === activeIndex
								? "search-highlight active"
								: "search-highlight",
					}),
				);

				return {
					query,
					activeIndex,
					matches,
					decos: DecorationSet.create(tr.doc, decos),
				};
			},
		},
		props: {
			decorations(state) {
				return this.getState(state).decos;
			},
		},
		view() {
			return {
				update: (view, prevState) => {
					const newState = searchPluginKey.getState(view.state);
					const oldState = searchPluginKey.getState(prevState);
					if (
						newState &&
						(!oldState ||
							oldState.query !== newState.query ||
							oldState.matches.length !== newState.matches.length ||
							oldState.activeIndex !== newState.activeIndex)
					) {
						view.dom.dispatchEvent(
							new CustomEvent("search-update", {
								detail: {
									count: newState.matches.length,
									activeIndex: newState.activeIndex,
								},
								bubbles: true,
							}),
						);

						if (
							newState.activeIndex !== -1 &&
							(!oldState ||
								oldState.activeIndex !== newState.activeIndex ||
								oldState.query !== newState.query)
						) {
							// scroll the active element into view safely without disturbing typing focus
							setTimeout(() => {
								const activeEl = view.dom.querySelector(
									".search-highlight.active",
								);
								if (activeEl) {
									activeEl.scrollIntoView({
										behavior: "smooth",
										block: "center",
									});
								}
							}, 10);
						}
					}
				},
			};
		},
	});
});

const inlineTagPluginKey = new PluginKey("inline-tag-plugin");

// Draw `#tag` / `[tag]` runs in the body as colour-coded pills while editing.
// Decoration-only: the underlying markdown text is untouched, so it round-trips
// back to the server exactly as typed. Code blocks and inline code are skipped.
const buildInlineTagDecos = (doc) => {
	const decos = [];
	doc.descendants((node, pos) => {
		if (node.type.name === "code_block") return false;
		if (!node.isText || !node.text) return;
		// Inline code is the `inlineCode` mark in Milkdown (not `code`):
		// a backticked `#tag` must stay literal code, not become a pill.
		if (
			node.marks.some(
				(m) => m.type.name === "inlineCode" || m.type.name === "code",
			)
		) {
			return;
		}
		let offset = 0;
		for (const part of splitInlineTags(node.text)) {
			if (part.type === "tag") {
				const color = tagColor(part.name);
				decos.push(
					Decoration.inline(pos + offset, pos + offset + part.raw.length, {
						class: "inline-tag-deco",
						"data-tag": part.name,
						style: `color:${color};border-color:${color};`,
					}),
				);
				offset += part.raw.length;
			} else {
				offset += part.value.length;
			}
		}
	});
	return DecorationSet.create(doc, decos);
};

const inlineTagPlugin = $prose(() => {
	return new Plugin({
		key: inlineTagPluginKey,
		state: {
			init(_config, state) {
				return { decos: buildInlineTagDecos(state.doc) };
			},
			apply(tr, old) {
				if (!tr.docChanged) {
					return { decos: old.decos.map(tr.mapping, tr.doc) };
				}
				return { decos: buildInlineTagDecos(tr.doc) };
			},
		},
		props: {
			decorations(state) {
				return this.getState(state).decos;
			},
		},
	});
});

const wikiLinkPluginKey = new PluginKey("wiki-link-plugin");

// The `[[Title]]` / `[[Title|label]]` runs in the doc's text (code skipped),
// with their positions: `shownFrom`/`shownTo` bound the title, or the label.
const findWikiLinks = (doc) => {
	const links = [];
	doc.descendants((node, pos) => {
		if (node.type.name === "code_block") return false;
		if (!node.isText || !node.text) return;
		if (
			node.marks.some(
				(m) => m.type.name === "inlineCode" || m.type.name === "code",
			)
		) {
			return;
		}
		let offset = 0;
		for (const part of splitWikiLinks(node.text)) {
			if (part.type === "link") {
				const from = pos + offset;
				links.push({
					from,
					to: from + part.raw.length,
					shownFrom: from + part.shownStart,
					shownTo: from + part.shownEnd,
					title: part.title,
					key: wikiLinkKey(part.title),
				});
				offset += part.raw.length;
			} else {
				offset += part.value.length;
			}
		}
	});
	return links;
};

// Each link is drawn as a link; one whose note doesn't exist (`found[key]` is
// null) as a missing one. Decoration-only, like the inline tags: the markdown
// stays `[[Title]]`. Unless the caret is in or against it, the brackets (and
// the `Title|` before a label) are hidden, so the link reads as its label.
const buildWikiLinkDecos = (doc, links, found, selection) => {
	const decos = [];
	for (const l of links) {
		const missing = found[l.key] === null;
		decos.push(
			Decoration.inline(l.from, l.to, {
				class: missing
					? "wikilink-deco wikilink-deco--missing"
					: "wikilink-deco",
				"data-wikilink": l.title,
			}),
		);
		const editing = selection.from <= l.to && selection.to >= l.from;
		if (!editing) {
			decos.push(
				Decoration.inline(l.from, l.shownFrom, { class: "wikilink-syntax" }),
				Decoration.inline(l.shownTo, l.to, { class: "wikilink-syntax" }),
			);
		}
	}
	return DecorationSet.create(doc, decos);
};

// `getFound()` reads the resolved links (`{ [key]: note | null }`) when the
// editor starts; later lookups arrive as this plugin's transaction meta.
// `onTitles` hears the doc's distinct link titles whenever they change.
// `onOpen(title)` opens a link's note.
const makeWikiLinkPlugin = ({ getFound, onTitles, onOpen }) =>
	$prose(
		() =>
			new Plugin({
				key: wikiLinkPluginKey,
				state: {
					init(_config, state) {
						const links = findWikiLinks(state.doc);
						const found = getFound();
						return {
							links,
							found,
							decos: buildWikiLinkDecos(
								state.doc,
								links,
								found,
								state.selection,
							),
						};
					},
					apply(tr, old, _oldState, state) {
						const meta = tr.getMeta(wikiLinkPluginKey);
						if (!tr.docChanged && !tr.selectionSet && !meta) return old;
						const links = tr.docChanged ? findWikiLinks(tr.doc) : old.links;
						const found = meta ?? old.found;
						return {
							links,
							found,
							decos: buildWikiLinkDecos(tr.doc, links, found, state.selection),
						};
					},
				},
				props: {
					decorations(state) {
						return this.getState(state).decos;
					},
					handleDOMEvents: {
						// A press on a link opens its note, unless the caret is
						// already in it (it is being edited) or its note doesn't
						// exist — then the press just places the caret, as on text.
						mousedown(view, event) {
							if (event.button !== 0) return false;
							const el = event.target?.closest?.("[data-wikilink]");
							if (!el) return false;
							const { links, found } = wikiLinkPluginKey.getState(view.state);
							const pos = view.posAtDOM(el, 0);
							const link = links.find((l) => pos >= l.from && pos <= l.to);
							if (!link || found[link.key] === null) return false;
							const { selection } = view.state;
							if (selection.from <= link.to && selection.to >= link.from) {
								return false;
							}
							event.preventDefault();
							onOpen(link.title);
							return true;
						},
					},
				},
				view(view) {
					let last = null;
					const report = (state) => {
						const { links } = wikiLinkPluginKey.getState(state);
						if (links === last) return;
						last = links;
						const titles = new Map();
						for (const l of links) {
							if (!titles.has(l.key)) titles.set(l.key, l.title);
						}
						onTitles([...titles.values()]);
					};
					report(view.state);
					return { update: (v) => report(v.state) };
				},
			}),
	);

const attachmentViewKey = new PluginKey("attachment-view");

// Builds the live viewer DOM for a pdf / video / audio attachment. Plain DOM
// (no React) — these render natively in the browser.
const buildAttachmentViewer = (href, label, category) => {
	const wrap = document.createElement("div");
	wrap.className = "pv-att-view";
	wrap.contentEditable = "false";
	if (category === "pdf") {
		const f = document.createElement("iframe");
		f.src = href;
		f.title = label || "PDF";
		f.className = "pv-att-pdf";
		wrap.appendChild(f);
	} else if (category === "video") {
		const v = document.createElement("video");
		v.src = href;
		v.controls = true;
		v.className = "pv-att-video";
		wrap.appendChild(v);
	} else if (category === "audio") {
		const a = document.createElement("audio");
		a.src = href;
		a.controls = true;
		a.className = "pv-att-audio";
		wrap.appendChild(a);
	}
	return wrap;
};

// Purely presentational: renders an inline pdf/video/audio viewer right after
// any attachment link, WITHOUT changing the document — the link stays a normal
// markdown link, so serialization/autosave are untouched. Widgets are keyed by
// href so the player DOM is reused (not reset) while editing elsewhere.
const buildAttachmentDecos = (doc) => {
	const decos = [];
	let seq = 0;
	doc.descendants((node, pos) => {
		if (!node.isText) return;
		const link = node.marks.find((m) => m.type.name === "link");
		const href = link?.attrs?.href;
		if (!href || !isAttachmentUrl(href)) return;
		const { category } = attachmentMeta(href);
		if (!["pdf", "video", "audio"].includes(category)) return;
		const end = pos + node.nodeSize;
		const key = `att-${category}-${href}-${seq++}`;
		decos.push(
			Decoration.widget(
				end,
				() => buildAttachmentViewer(href, node.text, category),
				{ key, side: 1 },
			),
		);
	});
	return DecorationSet.create(doc, decos);
};

const attachmentViewPlugin = $prose(
	() =>
		new Plugin({
			key: attachmentViewKey,
			state: {
				init: (_, state) => buildAttachmentDecos(state.doc),
				apply: (tr, old) =>
					tr.docChanged ? buildAttachmentDecos(tr.doc) : old,
			},
			props: {
				decorations(state) {
					return this.getState(state);
				},
			},
		}),
);

function MilkdownEditor({
	noteId,
	initialMarkdown,
	onChange,
	onFiles,
	searchQuery,
	searchAction,
	editorApiRef,
}) {
	const onChangeRef = useRef(onChange);
	onChangeRef.current = onChange;
	const onFilesRef = useRef(onFiles);
	onFilesRef.current = onFiles;
	// What floats over the text: a "/" or "[[" menu, the bar on a selection.
	const [menu, setMenu] = useState(null);
	const [bar, setBar] = useState(null);
	const [linking, setLinking] = useState(false);
	const linkingRef = useRef(false);
	linkingRef.current = linking;
	const menuRef = useRef(null);
	const editorRef = useRef(null);

	// `[[Title]]` links: the plugin reports the titles in the doc, they are
	// resolved here (cached per title), and the results go back to the plugin
	// so a link to a note that doesn't exist is drawn as missing.
	const navigate = useNavigate();
	const [linkTitles, setLinkTitles] = useState([]);
	const foundLinks = useResolveNoteLinks(linkTitles, noteId);
	const foundLinksRef = useRef(foundLinks);
	foundLinksRef.current = foundLinks;
	const fetchNoteLink = useFetchNoteLink(noteId);
	const openLinkRef = useRef(null);
	openLinkRef.current = (title) => {
		fetchNoteLink(title)
			.then((note) => {
				if (note?.id) navigate(`/notes/${note.id}`);
			})
			.catch(() => {});
	};

	const initialMarkdownRef = useRef(initialMarkdown);

	useEditor((root) => {
		// Links aren't navigable in edit mode, so an attachment link can't be
		// opened by clicking. Intercept clicks on attachment anchors and open
		// them in a new tab (non-attachment links keep normal editing behaviour).
		root.addEventListener("click", (e) => {
			const a = e.target?.closest?.("a[href]");
			const href = a?.getAttribute("href");
			if (href && isAttachmentUrl(href)) {
				e.preventDefault();
				window.open(href, "_blank", "noopener");
			}
		});

		// Custom image node view: renders the image at its stored `?w` width and
		// adds a corner drag handle to resize it. Aspect ratio is kept by only
		// ever setting width (height stays auto). On release we persist the new
		// width back into the image `src` query param so it round-trips through
		// markdown and autosaves.
		const imageResizeView = $view(
			imageSchema.node,
			() => (node, view, getPos) => {
				const dom = document.createElement("span");
				dom.className = "pv-img-wrap";
				const img = document.createElement("img");
				img.className = "pv-img";
				const handle = document.createElement("span");
				handle.className = "pv-img-handle";
				handle.contentEditable = "false";
				dom.append(img, handle);

				const applyAttrs = (n) => {
					// Strip any legacy `?w=` from the query — it breaks token-auth
					// CDNs. Width now lives in the fragment (`#w=`), which the
					// browser never sends, so it's safe to keep on the src.
					img.src = stripQueryWidth(n.attrs.src || "");
					img.alt = n.attrs.alt || "";
					if (n.attrs.title) img.title = n.attrs.title;
					const w = widthFromUrl(n.attrs.src || "");
					img.style.width = w ? `${w}px` : "";
				};
				applyAttrs(node);

				let dragging = false;
				let startX = 0;
				let startW = 0;
				const onMove = (e) => {
					if (!dragging) return;
					const max = dom.parentElement?.clientWidth || 2000;
					const next = Math.max(
						60,
						Math.min(startW + (e.clientX - startX), max),
					);
					img.style.width = `${Math.round(next)}px`;
				};
				const onUp = () => {
					if (!dragging) return;
					dragging = false;
					document.removeEventListener("pointermove", onMove);
					document.removeEventListener("pointerup", onUp);
					const pos = typeof getPos === "function" ? getPos() : null;
					if (pos == null) return;
					const cur = view.state.doc.nodeAt(pos);
					if (!cur) return;
					const finalW = Math.round(img.getBoundingClientRect().width);
					const newSrc = withWidth(cur.attrs.src || "", finalW);
					if (newSrc === cur.attrs.src) return;
					view.dispatch(
						view.state.tr.setNodeMarkup(pos, null, {
							...cur.attrs,
							src: newSrc,
						}),
					);
				};
				handle.addEventListener("pointerdown", (e) => {
					e.preventDefault();
					e.stopPropagation();
					dragging = true;
					startX = e.clientX;
					startW = img.getBoundingClientRect().width;
					document.addEventListener("pointermove", onMove);
					document.addEventListener("pointerup", onUp);
				});

				return {
					dom,
					// Image is an atomic leaf — ignore DOM mutations we make ourselves.
					ignoreMutation: () => true,
					update: (updated) => {
						if (updated.type.name !== "image") return false;
						applyAttrs(updated);
						return true;
					},
					selectNode: () => dom.classList.add("selected"),
					deselectNode: () => dom.classList.remove("selected"),
					destroy: () => {
						document.removeEventListener("pointermove", onMove);
						document.removeEventListener("pointerup", onUp);
					},
				};
			},
		);

		// Code-block node view: ```mermaid fences render the diagram, with a
		// per-block toggle (top-right) to switch between the rendered diagram
		// (view) and the editable source (edit) — not both at once. Non-mermaid
		// code blocks keep the default `<pre><code>` look. Mermaid is lazy-loaded.
		let cbViewSeq = 0;
		const mermaidCodeView = $view(codeBlockSchema.node, () => (node) => {
			cbViewSeq += 1;
			const viewId = cbViewSeq;
			const dom = document.createElement("div");
			dom.className = "pv-codeblock";
			const toggle = document.createElement("button");
			toggle.type = "button";
			toggle.className = "pv-mermaid-toggle";
			toggle.contentEditable = "false";
			const pre = document.createElement("pre");
			const code = document.createElement("code");
			pre.appendChild(code);
			const preview = document.createElement("div");
			preview.className = "pv-mermaid";
			preview.contentEditable = "false";
			dom.append(toggle, pre, preview);

			const isMermaid = (n) =>
				(n.attrs.language || "").trim().toLowerCase() === "mermaid";

			// New/empty mermaid blocks open in edit mode; ones with content open
			// in view mode. State is per-block and sticky until the user toggles.
			let editing = isMermaid(node) && node.textContent.trim() === "";
			let curNode = node;
			let timer = null;
			let lastChart = null;

			// Render the SVG (debounced). Caller guarantees mermaid + view mode.
			// Bail when the content is unchanged so repeated `update()` calls (from
			// selection/decoration churn) don't perpetually reset the debounce and
			// starve the render.
			const renderPreview = (n) => {
				const chart = n.textContent;
				if (chart === lastChart) return;
				lastChart = chart;
				if (timer) clearTimeout(timer);
				timer = setTimeout(() => {
					const src = chart.trim();
					if (!src) {
						preview.innerHTML = "";
						return;
					}
					renderMermaid(`cb-${viewId}`, src)
						.then((svg) => {
							preview.innerHTML = svg;
						})
						.catch((e) => {
							preview.innerHTML = "";
							const err = document.createElement("div");
							err.className = "pv-mermaid-error";
							err.textContent = e?.message || String(e);
							preview.appendChild(err);
						});
				}, 250);
			};

			// Show source vs diagram based on `editing`; non-mermaid is always source.
			const applyMode = (n) => {
				const mer = isMermaid(n);
				dom.classList.toggle("pv-codeblock--mermaid", mer);
				toggle.style.display = mer ? "" : "none";
				if (!mer) {
					pre.style.display = "";
					preview.style.display = "none";
					return;
				}
				if (editing) {
					pre.style.display = "";
					preview.style.display = "none";
					toggle.textContent = "view";
					toggle.title = "Show rendered diagram";
				} else {
					pre.style.display = "none";
					preview.style.display = "";
					toggle.textContent = "edit";
					toggle.title = "Edit diagram source";
					renderPreview(n);
				}
			};

			// Toggle on `mousedown` (not click): preventDefault + stopPropagation
			// keep ProseMirror from swallowing it as an editor selection, so the
			// switch fires reliably.
			toggle.addEventListener("mousedown", (e) => {
				e.preventDefault();
				e.stopPropagation();
				editing = !editing;
				applyMode(curNode);
			});

			applyMode(node);

			return {
				dom,
				contentDOM: code,
				// Only real edits to the source <code> should make ProseMirror
				// re-read the DOM. Everything else — our toggle/preview chrome AND
				// the `pre`/preview style changes from applyMode — must be ignored,
				// otherwise PM rebuilds the whole node view on each toggle and
				// resets the view/edit state.
				ignoreMutation: (m) => !code.contains(m.target),
				update: (updated) => {
					if (updated.type.name !== "code_block") return false;
					curNode = updated;
					applyMode(updated);
					return true;
				},
				destroy: () => {
					if (timer) clearTimeout(timer);
				},
			};
		});

		const wikiLinkPlugin = makeWikiLinkPlugin({
			getFound: () => foundLinksRef.current,
			onTitles: (titles) =>
				setLinkTitles((prev) =>
					prev.join("\n") === titles.join("\n") ? prev : titles,
				),
			onOpen: (title) => openLinkRef.current(title),
		});

		const changePlugin = makeChangePlugin({
			markdown: initialMarkdownRef.current || "",
			onChange: (markdown) => onChangeRef.current?.(markdown),
		});
		const floatPlugin = makeFloatPlugin({
			onMenu: setMenu,
			// the bar stays while a link's address is typed in it
			onBar: (next) => {
				if (next || !linkingRef.current) setBar(next);
			},
			onKey: (event) => menuRef.current?.onKey(event) ?? false,
			onFiles: (files) => onFilesRef.current?.(files),
		});

		const editor = Editor.make()
			.config((ctx) => {
				ctx.set(rootCtx, root);
				ctx.set(defaultValueCtx, initialMarkdownRef.current || "");
				// Make the drag-and-drop position indicator visible: Milkdown's
				// default `color: false` leaves the indicator with no background,
				// so it's invisible on the dark theme. Set a bright accent + width
				// so you can see exactly which line a dropped image will land on.
				ctx.set(dropCursorConfig.key, {
					width: 3,
					color: "var(--vp-accent)",
					class: "milkdown-drop-indicator",
				});
				ctx.update(editorViewOptionsCtx, (prev) => ({
					...prev,
					attributes: {
						class: "pv-milkdown-editor",
						spellcheck: "false",
					},
				}));
				// GFM lets a *single* `~` open a strikethrough, so a note that uses
				// `~` for "approximately" ("(€115k) - mutuo ... = ~€80k") renders
				// struck through between the two tildes. Worse than the chat case:
				// the editor serialises back, so an edit would save that as a real
				// `~~strikethrough~~` and corrupt the note. Require `~~`.
				ctx.set(remarkGFMPlugin.options.key, { singleTilde: false });
				// Write `[[Title]]` links back as typed: by default every `[` in
				// text is escaped, which would save them as `\[\[Title]]`.
				ctx.update(remarkStringifyOptionsCtx, (prev) => ({
					...prev,
					// the note's own bullets, for a list that's written again
					bullet:
						initialMarkdownRef.current?.match(/^\s*([*+-]) /m)?.[1] ?? "-",
					rule: "-",
					join: [...(prev.join ?? []), joinLists],
					handlers: { ...prev.handlers, text: serializeTextKeepingWikiLinks },
				}));
			})
			.use(commonmark)
			.use(gfm)
			.use(history)
			.use(clipboard)
			.use(cursor)
			.use(trailing)
			.use(searchHighlightPlugin)
			.use(inlineTagPlugin)
			.use(wikiLinkPlugin)
			.use(imageResizeView)
			.use(mermaidCodeView)
			.use(attachmentViewPlugin)
			.use(calloutPlugin)
			.use(changePlugin)
			.use(floatPlugin);

		editorRef.current = editor;
		return editor;
	}, []);

	useEffect(() => {
		if (!editorRef.current) return;
		try {
			editorRef.current.action((ctx) => {
				const view = ctx.get(editorViewCtx);
				if (!view?.state) return;
				const tr = view.state.tr.setMeta(searchPluginKey, searchQuery || "");
				view.dispatch(tr);

				// Manually trigger the event after dispatching the query update
				// because sometimes the view update hook in the plugin misses the first render
				const newState = searchPluginKey.getState(view.state);
				if (newState) {
					view.dom.dispatchEvent(
						new CustomEvent("search-update", {
							detail: {
								count: newState.matches.length,
								activeIndex: newState.activeIndex,
							},
							bubbles: true,
						}),
					);
				}
			});
		} catch {
			// ignore errors if view is destroyed
		}
	}, [searchQuery]);

	useEffect(() => {
		if (!editorRef.current || !searchAction) return;
		try {
			editorRef.current.action((ctx) => {
				const view = ctx.get(editorViewCtx);
				if (!view?.state) return;
				const tr = view.state.tr.setMeta(searchPluginKey, {
					action: searchAction.dir,
				});
				view.dispatch(tr);
			});
		} catch {}
	}, [searchAction]);

	useEffect(() => {
		if (!editorRef.current) return;
		try {
			editorRef.current.action((ctx) => {
				const view = ctx.get(editorViewCtx);
				if (!view?.state) return;
				view.dispatch(view.state.tr.setMeta(wikiLinkPluginKey, foundLinks));
			});
		} catch {
			// editor not ready yet: the plugin reads foundLinksRef when it starts
		}
	}, [foundLinks]);

	// Expose an imperative `insertMarkdown` so the toolbar can drop attachment
	// markdown in at the caret. Parses the snippet to a ProseMirror slice and
	// replaces the current selection.
	useEffect(() => {
		if (!editorApiRef) return;
		editorApiRef.current = {
			focus: () => {
				try {
					editorRef.current?.action((ctx) => {
						const view = ctx.get(editorViewCtx);
						const { doc, tr } = view.state;
						const start = TextSelection.near(doc.resolve(0));
						view.dispatch(tr.setSelection(start));
						view.focus();
					});
				} catch {}
			},
			insertMarkdown: (md) => {
				const editor = editorRef.current;
				if (!editor || !md) return;
				try {
					editor.action((ctx) => {
						const view = ctx.get(editorViewCtx);
						const parser = ctx.get(parserCtx);
						const doc = parser(md);
						if (!view || !doc) return;
						const slice = doc.slice(0);
						view.dispatch(
							view.state.tr.replaceSelection(slice).scrollIntoView(),
						);
						view.focus();
					});
				} catch {}
			},
		};
		return () => {
			if (editorApiRef) editorApiRef.current = null;
		};
	}, [editorApiRef]);

	const withView = (fn) =>
		editorRef.current?.action((ctx) => fn(ctx.get(editorViewCtx), ctx));

	return (
		<>
			<Milkdown />
			{menu && (
				<FloatMenu
					ref={menuRef}
					menu={menu}
					onBlock={(at, block) => withView((v) => insertBlock(v, at, block))}
					onLink={(at, title) => withView((v) => insertLink(v, at, title))}
				/>
			)}
			{bar && (
				<FloatBar
					bar={bar}
					linking={linking}
					setLinking={(on) => {
						linkingRef.current = on;
						setLinking(on);
						if (!on) withView((v) => v.focus());
					}}
					call={(command, payload) =>
						withView((v, ctx) => {
							ctx.get(commandsCtx).call(command.key, payload);
							v.focus();
						})
					}
					apply={(fn) =>
						withView((v) => {
							fn(v.state, v.dispatch);
							v.focus();
						})
					}
				/>
			)}
		</>
	);
}

export default function MilkdownEditorComp({
	noteId,
	initialMarkdown,
	onChange,
	onFiles,
	searchQuery,
	searchAction,
	onSearchUpdate,
	editorApiRef,
}) {
	const wrapperRef = useRef(null);
	const [hoveredCell, setHoveredCell] = useState(null);
	const [copiedCell, setCopiedCell] = useState(null);

	useEffect(() => {
		const wrapper = wrapperRef.current;
		if (!wrapper) return;

		const handleMouseMove = (e) => {
			const cell = e.target.closest("td, th");
			if (cell && wrapper.contains(cell)) {
				setHoveredCell(cell);
			} else {
				const isCopyBtn = e.target.closest(".pv-cell-copy-btn");
				if (!isCopyBtn) {
					setHoveredCell(null);
				}
			}
		};

		wrapper.addEventListener("mousemove", handleMouseMove);
		return () => wrapper.removeEventListener("mousemove", handleMouseMove);
	}, []);

	const onSearchUpdateRef = useRef(onSearchUpdate);
	onSearchUpdateRef.current = onSearchUpdate;

	useEffect(() => {
		const wrapper = wrapperRef.current;
		if (!wrapper) return;
		const handler = (e) => {
			if (onSearchUpdateRef.current) onSearchUpdateRef.current(e.detail);
		};
		// ProseMirror view.dom might be attached deeper, use capture phase just in case
		wrapper.addEventListener("search-update", handler, true);
		return () => wrapper.removeEventListener("search-update", handler, true);
	}, []);

	const handleCopy = () => {
		if (hoveredCell) {
			navigator.clipboard.writeText(hoveredCell.innerText);
			setCopiedCell(hoveredCell);
			setTimeout(() => {
				setCopiedCell((prev) => (prev === hoveredCell ? null : prev));
			}, 3000);
		}
	};

	const renderCopyBtn = (cell, isCopied) => {
		if (!cell || !wrapperRef.current) return null;
		const rect = cell.getBoundingClientRect();
		const wrapperRect = wrapperRef.current.getBoundingClientRect();

		return (
			<button
				type="button"
				key={isCopied ? "copied" : "hovered"}
				className={`pv-cell-copy-btn${isCopied ? " is-copied" : ""}`}
				style={{
					"--copy-top": `${rect.top - wrapperRect.top + 2}px`,
					"--copy-left": `${rect.right - wrapperRect.left - 24}px`,
				}}
				// Keep the editor's focus/selection — the old <div> never took focus.
				onMouseDown={(e) => e.preventDefault()}
				onClick={isCopied ? undefined : handleCopy}
				title={isCopied ? "Copied!" : "Copy cell content"}
				aria-label={isCopied ? "Copied!" : "Copy cell content"}
			>
				{isCopied ? "✓" : "📋"}
			</button>
		);
	};

	return (
		<div ref={wrapperRef} className="pv-milkdown-wrapper">
			{copiedCell && renderCopyBtn(copiedCell, true)}
			{hoveredCell &&
				hoveredCell !== copiedCell &&
				renderCopyBtn(hoveredCell, false)}

			<MilkdownProvider>
				<MilkdownEditor
					noteId={noteId}
					initialMarkdown={initialMarkdown}
					onChange={onChange}
					onFiles={onFiles}
					searchQuery={searchQuery}
					searchAction={searchAction}
					editorApiRef={editorApiRef}
				/>
			</MilkdownProvider>
		</div>
	);
}
