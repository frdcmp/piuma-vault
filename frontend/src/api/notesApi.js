import axiosInstance from "./axiosInstance";

// ── Notes CRUD ────────────────────────────────────────────────────────────

export const fetchNotes = async (params = {}) => {
	const { data } = await axiosInstance.get("/admin/notes", { params });
	return data;
};

const UUID_RE =
	/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export const fetchNote = async (id) => {
	if (!UUID_RE.test(id)) {
		throw new Error(`Invalid note ID: ${id}`);
	}
	const { data } = await axiosInstance.get(`/admin/notes/${id}`);
	return data;
};

export const createNote = async (payload) => {
	const { data } = await axiosInstance.post("/admin/notes", payload);
	return data;
};

export const updateNote = async ({ id, ...payload }) => {
	if (!UUID_RE.test(id)) {
		throw new Error(`Invalid note ID for update: ${id}`);
	}
	const { data } = await axiosInstance.put(`/admin/notes/${id}`, payload);
	return data;
};

// Soft delete — moves the note to the trash (sets deleted_at server-side). The
// note keeps its content, folder and attachments and can be restored.
export const deleteNote = async (id) => {
	if (!UUID_RE.test(id)) {
		throw new Error(`Invalid note ID for delete: ${id}`);
	}
	const { data } = await axiosInstance.delete(`/admin/notes/${id}`);
	return data;
};

// ── Ask ───────────────────────────────────────────────────────────────────

// A question answered from the notes: `{ answer, sources: [{ n, id, title,
// heading, anchor }] }`, the `[n]` in the answer being the sources' numbers.
export const askNotes = async (question) => {
	const { data } = await axiosInstance.post("/admin/notes/ask", { question });
	return data;
};

// ── [[Title]] links ───────────────────────────────────────────────────────

// A note's links both ways: `{ from: [{ id, title, folder }], to: [{ title, id,
// folder }] }`; one in `to` with no id isn't written yet.
export const fetchNoteLinks = async (id) => {
	const { data } = await axiosInstance.get(`/admin/notes/${id}/links`);
	return data;
};

// The note a `[[Title]]` link names (`{ id, title, folder }`), or null when no
// note has that title. `from` is the linking note: with several notes of that
// title, one in its folder wins.
export const resolveNoteLink = async (title, from) => {
	try {
		const { data } = await axiosInstance.get("/admin/notes/resolve", {
			params: { title, from: UUID_RE.test(from ?? "") ? from : undefined },
		});
		return data;
	} catch (e) {
		if (e.response?.status === 404) return null;
		throw e;
	}
};

// ── Trash ─────────────────────────────────────────────────────────────────

export const fetchTrash = async (params = {}) => {
	const { data } = await axiosInstance.get("/admin/notes/trash", { params });
	return data;
};

export const restoreNote = async (id) => {
	if (!UUID_RE.test(id)) {
		throw new Error(`Invalid note ID for restore: ${id}`);
	}
	const { data } = await axiosInstance.put(`/admin/notes/${id}/restore`);
	return data;
};

// Permanent delete — removes the note for good and purges its S3 attachments.
export const permanentlyDeleteNote = async (id) => {
	if (!UUID_RE.test(id)) {
		throw new Error(`Invalid note ID for permanent delete: ${id}`);
	}
	const { data } = await axiosInstance.delete(`/admin/notes/${id}/permanent`);
	return data;
};

// Permanently delete every note currently in the trash.
export const emptyTrash = async () => {
	const { data } = await axiosInstance.delete("/admin/notes/trash");
	return data;
};

// ── Version history ───────────────────────────────────────────────────────
//
// Snapshots of a note's previous states, written server-side by a DB trigger
// on every content-bearing update (manual edit, AI agent, share link, …).

export const fetchNoteVersions = async (id) => {
	if (!UUID_RE.test(id)) {
		throw new Error(`Invalid note ID for versions: ${id}`);
	}
	const { data } = await axiosInstance.get(`/admin/notes/${id}/versions`);
	return data;
};

export const fetchNoteVersion = async (id, versionId) => {
	if (!UUID_RE.test(id)) {
		throw new Error(`Invalid note ID for version: ${id}`);
	}
	const { data } = await axiosInstance.get(
		`/admin/notes/${id}/versions/${versionId}`,
	);
	return data;
};

// Restore copies the snapshot back onto the live note. The current state is
// snapshotted first (by the same trigger), so a restore is itself undoable.
export const restoreNoteVersion = async ({ id, versionId }) => {
	if (!UUID_RE.test(id)) {
		throw new Error(`Invalid note ID for version restore: ${id}`);
	}
	const { data } = await axiosInstance.post(
		`/admin/notes/${id}/versions/${versionId}/restore`,
	);
	return data;
};

// ── Metadata ──────────────────────────────────────────────────────────────

export const fetchTags = async () => {
	const { data } = await axiosInstance.get("/admin/notes/tags");
	return data;
};

export const fetchFolders = async () => {
	const { data } = await axiosInstance.get("/admin/notes/folders");
	return data;
};

export const searchFolders = async (q, limit = 20) => {
	const { data } = await axiosInstance.get("/admin/notes/folders/search", {
		params: { q, limit },
	});
	return data;
};

// Folders are ephemeral — renaming/moving one bulk-rewrites the `folder` path
// prefix on every note under `from` (and its subfolders) to `to`.
export const renameFolder = async ({ from, to }) => {
	const { data } = await axiosInstance.put("/admin/notes/folders/rename", {
		from,
		to,
	});
	return data;
};

// ── Browse (lazy-load) ────────────────────────────────────────────────────

export const browseFolder = async (path = "/") => {
	const { data } = await axiosInstance.get("/admin/notes/browse", {
		params: { path },
	});
	return data;
};
