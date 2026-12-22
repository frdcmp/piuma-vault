import { useDeferredValue, useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { PvButton, PvUpload } from "@/ui";
import { useNoteLinks } from "../../../queries";
import { isAttachmentUrl } from "../../../utils/attachments";
import { headingsOf } from "../../../utils/headings";

const LINK_RE = /!?\[([^\]]*)\]\((\S+?)\)/g;

// The files a note links to, each once.
const filesOf = (markdown) => {
	const files = new Map();
	for (const [, label, url] of markdown.matchAll(LINK_RE)) {
		if (!isAttachmentUrl(url) || files.has(url)) continue;
		const name = url.split(/[?#]/)[0].split("/").pop();
		files.set(url, label || decodeURIComponent(name));
	}
	return [...files].map(([url, name]) => ({ url, name }));
};

// The heading the reader is under: the last one above the top of the page.
function useCurrentHeading(scroller, headings) {
	const [current, setCurrent] = useState(0);
	useEffect(() => {
		const el = scroller.current;
		if (!el || !headings.length) return;
		const read = () => {
			const top = el.getBoundingClientRect().top + 80;
			const all = el.querySelectorAll(
				".ProseMirror :is(h1, h2, h3, h4, h5, h6)",
			);
			let n = 0;
			all.forEach((h, i) => {
				if (h.getBoundingClientRect().top <= top) n = i;
			});
			setCurrent(n);
		};
		read();
		el.addEventListener("scroll", read, { passive: true });
		return () => el.removeEventListener("scroll", read);
	}, [scroller, headings]);
	return current;
}

function Block({ title, children }) {
	return (
		<section className="note-rail-block">
			<h2 className="note-rail-title">{title}</h2>
			{children}
		</section>
	);
}

// Beside the note (under it when there's no room): its headings, the notes that
// link to it, the ones it links to, its files.
export default function NoteRail({
	noteId,
	folder,
	content,
	scroller,
	onHeading,
	onAttach,
	attaching,
}) {
	const text = useDeferredValue(content);
	const headings = useMemo(() => headingsOf(text), [text]);
	const files = useMemo(() => filesOf(text), [text]);
	const { data: links } = useNoteLinks(noteId);
	const current = useCurrentHeading(scroller, headings);
	const base = Math.min(...headings.map((h) => h.level));

	return (
		<aside className="note-rail" aria-label="About this note">
			{headings.length > 1 && (
				<Block title="On this page">
					{headings.map((h) => (
						<button
							key={h.n}
							type="button"
							className={`note-rail-row${h.n === current ? " is-current" : ""}`}
							style={{ "--depth": Math.min(h.level - base, 3) }}
							onClick={() => onHeading(h.slug)}
						>
							{h.text}
						</button>
					))}
				</Block>
			)}
			{links?.from.length > 0 && (
				<Block title="Linked from">
					{links.from.map((n) => (
						<Link key={n.id} to={`/notes/${n.id}`} className="note-rail-row">
							{n.title}
						</Link>
					))}
				</Block>
			)}
			{links?.to.length > 0 && (
				<Block title="Links to">
					{links.to.map((n) =>
						n.id ? (
							<Link
								key={n.title}
								to={`/notes/${n.id}`}
								className="note-rail-row"
							>
								{n.title}
							</Link>
						) : (
							<Link
								key={n.title}
								to="/notes/new"
								state={{ title: n.title, folder }}
								className="note-rail-row is-missing"
								title="Not written yet: write it"
							>
								+ {n.title}
							</Link>
						),
					)}
				</Block>
			)}
			<Block title="Files">
				{files.map((f) => (
					<a
						key={f.url}
						href={f.url}
						target="_blank"
						rel="noopener noreferrer"
						className="note-rail-row"
					>
						{f.name}
					</a>
				))}
				<PvUpload onFiles={onAttach} disabled={attaching}>
					<PvButton size="sm" variant="ghost" loading={attaching} icon="📎">
						Attach a file
					</PvButton>
				</PvUpload>
			</Block>
		</aside>
	);
}
