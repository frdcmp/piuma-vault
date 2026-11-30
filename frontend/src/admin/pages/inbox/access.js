import { dueBucket, formatDate, formatTime } from "../../../utils/dateTime";

// What Pigeon may tell or do for the people who write: the words and the small
// sums the access screens share (as the phone's util/access.js). No tool is
// named here: they come from the vault's catalogue.

// How long a permission holds: minutes, "night" (the end of today), or none.
export const ENDS = [
	{ value: "none", label: "Until I take it away" },
	{ value: "60", label: "1 hour" },
	{ value: "night", label: "Today" },
	{ value: "1440", label: "1 day" },
	{ value: "10080", label: "1 week" },
];
export const endOf = (long) => {
	if (!long || long === "none") return null;
	const d = new Date();
	if (long === "night") {
		d.setHours(23, 59, 59, 999);
		return d.toISOString();
	}
	return new Date(d.getTime() + Number(long) * 60000).toISOString();
};

// How long telling is paused: minutes, "morning" (tomorrow 08:00), or none
// (until it's resumed).
export const PAUSES = [
	{ value: "60", label: "1 hour" },
	{ value: "240", label: "4 hours" },
	{ value: "morning", label: "Until tomorrow" },
	{ value: "none", label: "Until I say" },
];
export const pauseUntil = (long) => {
	if (long === "none") return null;
	const d = new Date();
	if (long === "morning") {
		d.setDate(d.getDate() + 1);
		d.setHours(8, 0, 0, 0);
		return d.toISOString();
	}
	return new Date(d.getTime() + Number(long) * 60000).toISOString();
};

// "until 18:00", "until 02 Apr, 2026 18:00", or nothing.
export const untilText = (until) => {
	if (!until) return "";
	if (dueBucket(until) === "today") return `until ${formatTime(until)}`;
	return `until ${formatDate(until)} ${formatTime(until)}`;
};

// A permission's name: `tool.level.mode` (a tool without levels has one, its
// first: "use").
export const permissionOf = (tool, level, mode) =>
	`${tool.tool}.${level || tool.levels?.[0]?.name || "use"}.${mode}`;

// A holder ({ kind: "contact" | "conversation" | "group", id }) as the API
// takes it.
export const holderInput = (holder) => ({ [`${holder.kind}_id`]: holder.id });

// What a permission of a tool that `targets` is on: one note ({ kind: "note",
// note_id, title, folder, trashed }) or a folder ({ kind: "folder", folder }),
// which is every note in and under it.

// "«Door codes»", or the folder's path.
export const targetLabel = (t) =>
	t.kind === "note" ? `«${t.title}»` : t.folder;
// A target as the API takes it.
export const targetInput = (t) =>
	t.kind === "note" ? { note_id: t.note_id } : { folder: t.folder };
export const sameTarget = (a, b) =>
	!!a &&
	!!b &&
	(a.kind === "note"
		? b.kind === "note" && a.note_id === b.note_id
		: b.kind === "folder" && a.folder === b.folder);
const within = (folder, top) => folder === top || folder.startsWith(`${top}/`);
// Whether what is held on `held` reaches `t`: the same note, or a folder `t`
// is in or under. A note whose folder isn't known is reached by its own grant
// only.
export const reaches = (held, t) =>
	!!held &&
	(held.kind === "note"
		? t.kind === "note" && held.note_id === t.note_id
		: !!t.folder && within(t.folder, held.folder));
// What the vault and Pigeon keep on people: never given, nor anything under it.
const PRIVATE = "/contacts";
export const isPrivate = (folder) => !!folder && within(folder, PRIVATE);
// The folders that can be given, from the ones that hold a note: each and the
// ones above it, never the top of the vault (it holds what is private).
export const foldersToGive = (folders) => {
	const all = new Set();
	for (const f of folders) {
		const parts = f.split("/").filter(Boolean);
		for (let i = 1; i <= parts.length; i++)
			all.add(`/${parts.slice(0, i).join("/")}`);
	}
	return [...all].filter((f) => !isPrivate(f)).sort();
};

// "Place · City", the tool alone when it has no levels, "Notes · «Door
// codes»" or "Notes · /shared" when it is on a note or a folder.
export const holdLabel = (p) =>
	[
		p?.label,
		p?.has_levels && p.level_label ? p.level_label : null,
		p?.target ? targetLabel(p.target) : null,
	]
		.filter(Boolean)
		.join(" · ");

export const MODE_LABEL = { ask: "Ask me", auto: "Auto" };
