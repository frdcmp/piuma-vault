import { useEffect, useMemo, useState } from "react";
import {
	PvButton,
	PvIconButton,
	PvModal,
	PvSpin,
	pvConfirm,
	pvMessage,
} from "@/ui";
import {
	useNote,
	useNoteVersion,
	useNoteVersions,
	useRestoreNoteVersion,
} from "../../../queries";
import { formatDateTime, timeAgo } from "../../../utils/dateTime";
import { noteAuthor } from "../../../utils/noteAuthor";
import { diffNote } from "../../../utils/noteDiff";
import "./NoteHistory.css";

const name = (source) => {
	const who = noteAuthor(source) ?? "an edit";
	return who[0].toUpperCase() + who.slice(1);
};

// The page saves at every pause in the typing: what one hand wrote within ten
// minutes is one change, `[{ version (what was before it), next (the version
// that followed it), created_at (its last save) }]`, newest first.
const TOGETHER_MS = 10 * 60 * 1000;
const changesOf = (versions) => {
	const changes = [];
	versions.forEach((v, i) => {
		const last = changes.at(-1);
		const typed = v.source === "user" || v.source === "share";
		if (
			typed &&
			last?.version.source === v.source &&
			new Date(last.created_at) - new Date(v.created_at) < TOGETHER_MS
		) {
			last.version = v;
		} else {
			changes.push({
				version: v,
				next: versions[i - 1],
				created_at: v.created_at,
			});
		}
	});
	return changes;
};

// One change: what the note was before it (its version) against what it became
// (the version after, or the note as it is now).
function Change({ noteId, version, next }) {
	const { data: before } = useNoteVersion(noteId, version.id);
	const { data: after } = useNoteVersion(noteId, next?.id ?? null);
	const { data: note } = useNote(noteId);
	const became = next ? after : note;
	const rows = useMemo(
		() => (before && became ? diffNote(before.content, became.content) : null),
		[before, became],
	);

	if (!rows) return <PvSpin block />;
	const moved = [
		before.title !== became.title && ["Title", before.title, became.title],
		(before.folder || "/") !== (became.folder || "/") && [
			"Folder",
			before.folder || "/",
			became.folder || "/",
		],
		String(before.tags) !== String(became.tags) && [
			"Tags",
			before.tags.join(", ") || "none",
			became.tags.join(", ") || "none",
		],
	].filter(Boolean);

	return (
		<div className="note-diff">
			{moved.map(([what, from, to]) => (
				<div key={what} className="note-diff-field">
					{what}: <del>{from}</del> → <ins>{to}</ins>
				</div>
			))}
			{rows.length === 0 && moved.length === 0 && (
				<div className="note-diff-skip">Nothing in the text changed.</div>
			)}
			{rows.map((row) =>
				row.skipped ? (
					<div key={row.key} className="note-diff-skip">
						⋯ {row.skipped} {row.skipped === 1 ? "line" : "lines"} the same
					</div>
				) : (
					<div key={row.key} className={`note-diff-line is-${row.type}`}>
						<span className="note-diff-sign" aria-hidden="true">
							{{ add: "+", del: "−", same: " " }[row.type]}
						</span>
						<span>
							{row.parts.map((p) =>
								p.changed ? (
									<mark key={p.key}>{p.text}</mark>
								) : (
									<span key={p.key}>{p.text}</span>
								),
							)}
						</span>
					</div>
				),
			)}
		</div>
	);
}

function History({ noteId, onClose }) {
	const { data, isLoading } = useNoteVersions(noteId);
	const changes = useMemo(() => changesOf(data?.data ?? []), [data]);
	const [picked, setPicked] = useState(null);
	const restore = useRestoreNoteVersion();

	const at = Math.max(
		0,
		changes.findIndex((c) => c.version.id === picked),
	);
	const change = changes[at];

	useEffect(() => {
		const onKey = (e) => {
			if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
			e.preventDefault();
			const to = changes[at + (e.key === "ArrowDown" ? 1 : -1)];
			if (to) setPicked(to.version.id);
		};
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, [changes, at]);

	const onRestore = async () => {
		const ok = await pvConfirm({
			title: "Undo back to here?",
			content:
				"The note goes back to what it was before this change. What it is now stays in the history.",
			okText: "Restore",
		});
		if (!ok) return;
		restore.mutate(
			{ id: noteId, versionId: change.version.id },
			{
				onSuccess: () => {
					pvMessage.success("Restored");
					onClose();
				},
				onError: (e) =>
					pvMessage.error(
						e?.response?.data?.error ?? "The note wasn't restored",
					),
			},
		);
	};

	if (isLoading) return <PvSpin block />;
	if (!change) {
		return (
			<p className="note-history-none">
				No changes yet: every one made to this note will be here.
			</p>
		);
	}
	const { version, next } = change;
	const { date, time } = formatDateTime(change.created_at);
	return (
		<div className="note-history">
			<div className="note-history-list">
				{changes.map(({ version: v, created_at }, i) => (
					<button
						key={v.id}
						type="button"
						className={`note-history-item${i === at ? " is-active" : ""}`}
						onClick={() => setPicked(v.id)}
					>
						<span className={`note-history-who src-${v.source ?? "none"}`}>
							{name(v.source)}
						</span>
						<span className="note-history-when">{timeAgo(created_at)}</span>
					</button>
				))}
			</div>
			<div className="note-history-change">
				<div className="note-history-bar">
					<span>
						{name(version.source)}, {date} {time}
					</span>
					<PvButton size="sm" loading={restore.isPending} onClick={onRestore}>
						Restore what was before
					</PvButton>
				</div>
				<Change
					key={version.id}
					noteId={noteId}
					version={version}
					next={next}
				/>
			</div>
		</div>
	);
}

// A note's changes, newest first: who made each, and what it changed.
export default function NoteHistory({ noteId }) {
	const [open, setOpen] = useState(false);
	const close = () => setOpen(false);
	return (
		<>
			<PvIconButton
				icon="🕘"
				label="History"
				onClick={() => setOpen(true)}
				aria-haspopup="dialog"
			/>
			<PvModal
				open={open}
				title="History"
				width="min(1000px, 94vw)"
				footer={null}
				onCancel={close}
			>
				<History noteId={noteId} onClose={close} />
			</PvModal>
		</>
	);
}
