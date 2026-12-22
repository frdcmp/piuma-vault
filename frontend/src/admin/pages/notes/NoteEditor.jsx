import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate, useParams } from "react-router-dom";
import { PvIconButton, PvInput, PvTextarea, pvMessage } from "@/ui";
import {
	useCreateNote,
	useNote,
	useUpdateNote,
	useUploadAttachment,
} from "../../../queries";
import useNoteControlsStore from "../../../store/noteControlsStore";
import useNotesWorkspaceStore from "../../../store/notesWorkspaceStore";
import useUiStore from "../../../store/uiStore";
import { attachmentMarkdown } from "../../../utils/attachments";
import { timeAgo } from "../../../utils/dateTime";
import { headingElement } from "../../../utils/headings";
import { noteAuthor } from "../../../utils/noteAuthor";
import NoteHistory from "../../components/notes/NoteHistory";
import SharePopover from "../../components/notes/SharePopover";
import MilkdownEditorComp from "./MilkdownEditorComp";
import { SaveDot } from "./NoteControls";
import NoteRail from "./NoteRail";
import NoteTags from "./NoteTags";
import "./NoteEditor.css";

const UUID_RE =
	/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

// A pause in the typing this long saves.
const SAVE_AFTER_MS = 1500;

const errorText = (e, fallback) => e?.response?.data?.error ?? fallback;

// One page per note. A new note keeps its page (and the caret) when its first
// save gives it an id: `state.draft` carries the page's key over.
export default function NoteEditor() {
	const { id } = useParams();
	const location = useLocation();
	const isNew = id === "new";
	const pageKey = isNew ? location.key : (location.state?.draft ?? id);
	if (!isNew && !UUID_RE.test(id)) return null; // NotesLayout redirects
	return <NotePage key={pageKey} pageKey={pageKey} id={isNew ? null : id} />;
}

function NotePage({ id, pageKey }) {
	const navigate = useNavigate();
	const location = useLocation();
	const isMobile = useUiStore((s) => s.isMobile);
	const { data: note, isError } = useNote(id);
	const { mutateAsync: createNote } = useCreateNote();
	const { mutateAsync: updateNote } = useUpdateNote();
	const uploadAttachment = useUploadAttachment();

	// What the page holds; null until the note is loaded.
	const [draft, setDraft] = useState(() =>
		id
			? null
			: {
					title: location.state?.title ?? "",
					content: "",
					tags: [],
					folder: location.state?.folder || "/",
				},
	);
	const [saveStatus, setSaveStatus] = useState("idle");
	// Bumped when the note changed elsewhere: the editor starts again from it.
	const [version, setVersion] = useState(0);

	const draftRef = useRef(draft);
	const idRef = useRef(id);
	const dirty = useRef(false);
	const saving = useRef(false);
	const savedAt = useRef(null);
	const timer = useRef(null);
	const mounted = useRef(false);
	const editorApi = useRef(null);
	const scroller = useRef(null);
	const titleRef = useRef(null);

	const openTab = useNotesWorkspaceStore((s) => s.openTab);
	const pinTab = useNotesWorkspaceStore((s) => s.pinTab);

	// ── Saving ──
	const save = useCallback(async () => {
		clearTimeout(timer.current);
		if (saving.current || !dirty.current) return;
		saving.current = true;
		dirty.current = false;
		if (mounted.current) setSaveStatus("saving");
		const body = {
			...draftRef.current,
			title: draftRef.current.title.trim() || "Untitled",
		};
		try {
			const isFirst = !idRef.current;
			const saved = isFirst
				? await createNote(body)
				: await updateNote({ id: idRef.current, ...body });
			idRef.current = saved.id;
			savedAt.current = saved.updated_at;
			saving.current = false;
			if (mounted.current) {
				setSaveStatus("saved");
				if (isFirst) {
					navigate(`/notes/${saved.id}`, {
						replace: true,
						state: { draft: pageKey },
					});
				}
			}
		} catch (e) {
			saving.current = false;
			dirty.current = true;
			if (mounted.current) setSaveStatus("error");
			pvMessage.error(errorText(e, "The note wasn't saved: trying again"));
			if (mounted.current) timer.current = setTimeout(save, 10_000);
			return;
		}
		// typed meanwhile
		if (dirty.current) save();
	}, [createNote, updateNote, navigate, pageKey]);

	const change = useCallback(
		(patch) => {
			draftRef.current = { ...draftRef.current, ...patch };
			setDraft(draftRef.current);
			dirty.current = true;
			// a changed note's tab stays (VSCode's way)
			if (idRef.current) pinTab(idRef.current);
			clearTimeout(timer.current);
			timer.current = setTimeout(save, SAVE_AFTER_MS);
		},
		[save, pinTab],
	);

	// Left with something unsaved: saved on the way out.
	useEffect(() => {
		mounted.current = true;
		return () => {
			mounted.current = false;
			clearTimeout(timer.current);
			save();
		};
	}, [save]);

	// ── The note as loaded, and as changed elsewhere ──
	const settle = useCallback((place) => {
		// the editor draws a moment after it mounts
		let tries = 0;
		const go = () => {
			const el = scroller.current;
			if (!el) return;
			if (el.querySelector(".ProseMirror")?.childElementCount) place(el);
			else if (tries++ < 60) requestAnimationFrame(go);
		};
		requestAnimationFrame(go);
	}, []);

	useEffect(() => {
		if (!note || note.id !== idRef.current) return;
		const first = draftRef.current === null;
		if (!first) {
			if (saving.current || dirty.current) return;
			// its own save, or a change it already shows
			const d = draftRef.current;
			const same =
				note.updated_at === savedAt.current ||
				(note.title === d.title &&
					note.content === d.content &&
					note.folder === d.folder &&
					String(note.tags) === String(d.tags));
			if (same) {
				savedAt.current = note.updated_at;
				return;
			}
		}
		const newText = !first && note.content !== draftRef.current.content;
		draftRef.current = {
			title: note.title || "",
			content: note.content || "",
			tags: note.tags || [],
			folder: note.folder || "/",
		};
		savedAt.current = note.updated_at;
		setDraft(draftRef.current);
		if (newText) {
			const top = scroller.current?.scrollTop ?? 0;
			setVersion((v) => v + 1);
			settle((el) => {
				el.scrollTop = top;
			});
		}
	}, [note, settle]);

	const goTo = useCallback((anchor) => {
		headingElement(
			scroller.current?.querySelector(".ProseMirror"),
			anchor,
		)?.scrollIntoView({ behavior: "smooth", block: "start" });
	}, []);

	// `/notes/<id>#heading` (a search's hit, a source of an answer) opens there.
	const loaded = draft !== null;
	useEffect(() => {
		const anchor = decodeURIComponent(location.hash.slice(1));
		if (loaded && anchor) settle(() => goTo(anchor));
	}, [loaded, location.hash, settle, goTo]);

	useEffect(() => {
		if (!id) titleRef.current?.focus();
	}, [id]);

	// ── The tab, the top bar and the search in the page ──
	const title = draft?.title;
	const folder = draft?.folder;
	useEffect(() => {
		if (!id || title == null) return;
		const t = title || "Untitled";
		openTab(id, {
			title: t,
			path: folder === "/" ? `/${t}` : `${folder}/${t}`,
		});
	}, [id, title, folder, openTab]);

	const controls = useNoteControlsStore();
	const { publish, clear } = controls;
	useEffect(() => {
		if (isMobile) clear();
		else publish({ noteId: id, saveStatus });
	}, [isMobile, id, saveStatus, publish, clear]);
	useEffect(() => () => clear(), [clear]);

	const attach = async (files) => {
		for (const file of files) await attachOne(file);
	};
	const attachOne = async (file) => {
		try {
			const { publicUrl, filename } = await uploadAttachment.mutateAsync({
				file,
				noteId: id,
			});
			if (!publicUrl) throw new Error("No public URL returned");
			editorApi.current?.insertMarkdown(
				attachmentMarkdown(filename, publicUrl),
			);
		} catch (e) {
			pvMessage.error(errorText(e, e.message ?? "The file wasn't attached"));
		}
	};

	const onContent = useCallback((content) => change({ content }), [change]);
	const path = useMemo(
		() => (folder ?? "/").split("/").filter(Boolean),
		[folder],
	);

	if (isError) {
		return <div className="notes-pixel-empty">This note can't be opened.</div>;
	}
	if (!draft) return <div className="notes-pixel-empty">Loading…</div>;

	const by = noteAuthor(note?.updated_by);
	return (
		<div className="note-editor">
			{isMobile && (
				<MobileBar
					id={id}
					title={title}
					saveStatus={saveStatus}
					controls={controls}
					onClose={() => navigate("/notes")}
				/>
			)}
			<div className="note-scroll" ref={scroller}>
				<article className="note-page">
					<header className="note-head">
						<div className="note-path">
							{path.length ? path.join(" / ") : "/"}
						</div>
						<PvTextarea
							ref={titleRef}
							variant="bare"
							autoSize
							rows={1}
							className="note-title"
							aria-label="Title"
							placeholder="Untitled"
							value={title}
							maxLength={500}
							onChange={(e) =>
								change({ title: e.target.value.replace(/\n/g, " ") })
							}
							onKeyDown={(e) => {
								if (e.key === "Enter" && !e.nativeEvent.isComposing) {
									e.preventDefault();
									editorApi.current?.focus();
								}
							}}
						/>
						<div className="note-meta">
							<span>
								{note
									? `Updated ${timeAgo(note.updated_at)}${by ? ` by ${by}` : ""}`
									: "Not saved yet"}
							</span>
							<NoteTags
								tags={draft.tags}
								onChange={(tags) => change({ tags })}
							/>
						</div>
					</header>
					<MilkdownEditorComp
						key={version}
						noteId={id ?? undefined}
						initialMarkdown={draft.content}
						onChange={onContent}
						onFiles={attach}
						searchQuery={controls.searchOpen ? controls.searchQuery : ""}
						searchAction={controls.searchAction}
						onSearchUpdate={({ count, activeIndex }) =>
							controls.setSearchResults(count, activeIndex)
						}
						editorApiRef={editorApi}
					/>
				</article>
				<NoteRail
					noteId={id}
					folder={folder}
					content={draft.content}
					scroller={scroller}
					onHeading={goTo}
					onAttach={attach}
					attaching={uploadAttachment.isPending}
				/>
			</div>
		</div>
	);
}

// The phone's bar over the note: back, search in the page, its history, its links.
function MobileBar({ id, title, saveStatus, controls, onClose }) {
	const { searchOpen, searchQuery, searchCount, searchIndex } = controls;
	const inputRef = useRef(null);
	useEffect(() => {
		if (searchOpen) inputRef.current?.focus();
	}, [searchOpen]);
	const step = (dir) => controls.setSearchAction({ dir, ts: Date.now() });

	return (
		<div className="editor-header note-mobile-header">
			<PvIconButton icon="◀" label="Back to notes" onClick={onClose} />
			{searchOpen ? (
				<div className="note-mobile-search">
					<PvInput
						ref={inputRef}
						size="sm"
						value={searchQuery}
						onChange={(e) => controls.setSearchQuery(e.target.value)}
						onKeyDown={(e) => {
							if (e.key === "Enter") step(e.shiftKey ? "prev" : "next");
							if (e.key === "Escape") controls.closeSearch();
						}}
						placeholder="Search in page…"
					/>
					<span className="note-mobile-search-count">
						{searchCount > 0 ? `${searchIndex + 1}/${searchCount}` : "0/0"}
					</span>
					<PvIconButton
						size="sm"
						icon="▼"
						label="Next"
						onClick={() => step("next")}
					/>
					<PvIconButton
						size="sm"
						variant="ghost"
						icon="×"
						label="Close search"
						onClick={controls.closeSearch}
					/>
				</div>
			) : (
				<>
					<span className="note-mobile-title">{title || "Untitled"}</span>
					<SaveDot status={saveStatus} />
					<PvIconButton
						icon="🔍"
						label="Search in page"
						onClick={controls.openSearch}
					/>
					{id && <NoteHistory noteId={id} />}
					{id && <SharePopover noteId={id} isMobile iconOnly />}
				</>
			)}
		</div>
	);
}
