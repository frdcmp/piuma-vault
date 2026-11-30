import axiosInstance from "./axiosInstance";

// ── The Inbox (Pigeon) ──────────────────────────────────────────────────────
//
// Pigeon brings in what people send (WhatsApp, Instagram, Gmail…), sorts it and
// proposes replies and vault tasks that wait for a tap. Everything is the
// signed-in user's own (`inbox.read` / `inbox.write`).

const BASE = "/admin/pigeon";

// ── Chats ───────────────────────────────────────────────────────────────────

export const fetchPigeonConversation = async (id) => {
	const { data } = await axiosInstance.get(`${BASE}/conversations/${id}`);
	return data;
};

export const fetchPigeonItems = async ({ id, before, limit }) => {
	const { data } = await axiosInstance.get(
		`${BASE}/conversations/${id}/items`,
		{ params: { before, limit } },
	);
	return data;
};

// `replyTo`: the message it answers (its id), where the channel has that.
export const sendPigeonMessage = async ({ id, text, replyTo }) => {
	const { data } = await axiosInstance.post(
		`${BASE}/conversations/${id}/send`,
		replyTo ? { text, reply_to: replyTo } : { text },
	);
	return data;
};

// A photo, video or file sent as the user's, the caption on it (`onProgress`:
// 0–1 as it goes up; `replyTo`: the message it answers).
export const sendPigeonFile = async ({
	id,
	file,
	caption,
	replyTo,
	onProgress,
}) => {
	const form = new FormData();
	form.append("file", file, file.name);
	if (caption) form.append("caption", caption);
	if (replyTo) form.append("reply_to", replyTo);
	const { data } = await axiosInstance.post(
		`${BASE}/conversations/${id}/send-file`,
		form,
		{
			// not the instance's JSON: axios would turn the form into JSON (the
			// browser puts the boundary in)
			headers: { "Content-Type": "multipart/form-data" },
			timeout: 10 * 60 * 1000,
			onUploadProgress: (e) =>
				onProgress?.(e.total ? Math.min(e.loaded / e.total, 1) : 0),
		},
	);
	return data;
};

// Auto replies back now, in a chat the user wrote in (they'd wait 10 minutes).
export const resumePigeonAuto = async (id) => {
	const { data } = await axiosInstance.post(
		`${BASE}/conversations/${id}/resume`,
	);
	return data;
};

export const resumePigeonPersonAuto = async (id) => {
	const { data } = await axiosInstance.post(
		`${BASE}/chats/person/${id}/resume`,
	);
	return data;
};

export const markPigeonRead = async (id) => {
	const { data } = await axiosInstance.post(`${BASE}/conversations/${id}/read`);
	return data;
};

// One email of a chat: "archive" (out of Gmail's inbox, kept, marked here) or
// "trash" (to Gmail's Trash, gone from the chat).
export const pigeonEmailAction = async ({ item, action }) => {
	const { data } = await axiosInstance.post(
		`${BASE}/items/${item}/email/${action}`,
	);
	return data;
};

// Away mode: { away: { reason, since, until } | null }; set from now (until:
// ISO, none: until you end it), or ended (Pigeon's chat then says what happened).
export const fetchPigeonAway = async () => {
	const { data } = await axiosInstance.get(`${BASE}/away`);
	return data;
};
export const setPigeonAway = async ({ reason, until }) => {
	const { data } = await axiosInstance.put(`${BASE}/away`, { reason, until });
	return data;
};
export const endPigeonAway = async () => {
	const { data } = await axiosInstance.delete(`${BASE}/away`);
	return data;
};

// A reply's words for your own box (no card): Pigeon starts writing
// ({ writing }) and the words are taken once they're there (takePigeonComposed).
export const composePigeonReply = async ({ id, instructions }) => {
	const { data } = await axiosInstance.post(
		`${BASE}/conversations/${id}/draft`,
		{ instructions: instructions || null, compose: true, later: true },
	);
	return data;
};

// The words Pigeon wrote for the box, taken once: { writing } (still at it),
// { text }, { error } or {}.
export const takePigeonComposed = async (id) => {
	const { data } = await axiosInstance.post(
		`${BASE}/conversations/${id}/composed`,
	);
	return data;
};

// Your emoji on a message, sent on its channel; "" takes it off.
export const reactToPigeonItem = async ({ item, emoji }) => {
	const { data } = await axiosInstance.post(`${BASE}/items/${item}/react`, {
		emoji,
	});
	return data;
};

// What counts in one chat: { own, effective, instructions } (your instructions
// for Pigeon in it).
export const fetchPigeonConversationAccess = async (id) => {
	const { data } = await axiosInstance.get(
		`${BASE}/access/conversations/${id}`,
	);
	return data;
};

// Your instructions for Pigeon in one chat ("" clears them).
export const setPigeonConversationInstructions = async ({
	id,
	instructions,
}) => {
	const { data } = await axiosInstance.put(
		`${BASE}/conversations/${id}/instructions`,
		{ instructions },
	);
	return data;
};

// switches: { reply?: off|ask|auto|inherit, alerts?: all|smart|quiet|off|inherit }
export const setPigeonConversationSwitches = async ({ id, ...switches }) => {
	const { data } = await axiosInstance.put(
		`${BASE}/conversations/${id}/switches`,
		switches,
	);
	return data;
};

export const fetchPigeonGeneral = async () => {
	const { data } = await axiosInstance.get(`${BASE}/general`);
	return data;
};

// A card's button: { kind, id, button, text? } (text: a draft's edited words,
// or an answer in the user's own words).
export const pressPigeonCard = async ({ kind, id, button, text }) => {
	const { data } = await axiosInstance.post(`${BASE}/cards/${kind}/${id}`, {
		button,
		text: text ?? null,
	});
	return data;
};

// ── People ──────────────────────────────────────────────────────────────────

export const fetchPigeonContacts = async (params = {}) => {
	const { data } = await axiosInstance.get(`${BASE}/contacts`, { params });
	return data;
};

export const fetchPigeonContact = async (id) => {
	const { data } = await axiosInstance.get(`${BASE}/contacts/${id}`);
	return data;
};

// Create (no contact_id) or change a contact.
export const setPigeonContact = async (payload) => {
	const { data } = await axiosInstance.put(`${BASE}/contacts`, payload);
	return data;
};

export const setPigeonContactNote = async ({ id, note }) => {
	const { data } = await axiosInstance.put(`${BASE}/contacts/${id}/note`, {
		note,
	});
	return data;
};

export const mergePigeonContacts = async ({ id, mergeId }) => {
	const { data } = await axiosInstance.post(`${BASE}/contacts/${id}/merge`, {
		merge_id: mergeId,
	});
	return data;
};

export const setPigeonContactSwitches = async ({ id, ...switches }) => {
	const { data } = await axiosInstance.put(
		`${BASE}/contacts/${id}/switches`,
		switches,
	);
	return data;
};

// The user's word on something Pigeon knows about a person: confirm, reject or delete.
export const judgePigeonFact = async ({ id, factId, verdict }) => {
	const { data } = await axiosInstance.post(
		`${BASE}/contacts/${id}/facts/${factId}`,
		{ verdict },
	);
	return data;
};

export const learnAllPigeonContacts = async ({ days } = {}) => {
	const { data } = await axiosInstance.post(`${BASE}/contacts/learn`, {
		days,
	});
	return data;
};

// ── Chats by person ─────────────────────────────────────────────────────────
//
// A person's chat is all their threads (WhatsApp, Instagram, email…) as one;
// a group stays its own chat.

// params: { filter?: "needs", connector?, q?, before?, limit? } → { chats }
export const fetchPigeonChats = async (params = {}) => {
	const { data } = await axiosInstance.get(`${BASE}/chats`, { params });
	return data;
};

export const fetchPigeonPersonChat = async (id) => {
	const { data } = await axiosInstance.get(`${BASE}/chats/person/${id}`);
	return data;
};

// A person's messages across their threads, or one channel's, or one account's
// (`conversation`: that thread only): { items, news, senders, more }.
export const fetchPigeonPersonItems = async ({
	id,
	connector,
	conversation,
	before,
	limit,
}) => {
	const { data } = await axiosInstance.get(`${BASE}/chats/person/${id}/items`, {
		params: { connector, conversation, before, limit },
	});
	return data;
};

export const markPigeonPersonRead = async (id) => {
	const { data } = await axiosInstance.post(`${BASE}/chats/person/${id}/read`);
	return data;
};

// An email as it was sent: { html } (null when it has none), fetched from Gmail.
export const fetchPigeonItemHtml = async (id) => {
	const { data } = await axiosInstance.get(`${BASE}/items/${id}/html`);
	return data;
};

// A message's file, to save on this computer (the browser's download).
export const downloadPigeonMedia = async ({ item, file, name }) => {
	const { data } = await axiosInstance.get(
		`${BASE}/items/${item}/media/${file}`,
		{ responseType: "blob" },
	);
	const url = URL.createObjectURL(data);
	const a = document.createElement("a");
	a.href = url;
	a.download = name || "file";
	document.body.appendChild(a);
	a.click();
	a.remove();
	setTimeout(() => URL.revokeObjectURL(url), 10_000);
};

// Names from the WhatsApp address book: { address_book, named, added, … }.
export const importPigeonWhatsappNames = async () => {
	const { data } = await axiosInstance.post(`${BASE}/contacts/whatsapp`);
	return data;
};

// ── Rules ───────────────────────────────────────────────────────────────────

export const fetchPigeonRules = async () => {
	const { data } = await axiosInstance.get(`${BASE}/rules`);
	return data;
};

export const setPigeonRule = async (payload) => {
	const { data } = await axiosInstance.put(`${BASE}/rules`, payload);
	return data;
};

export const deletePigeonRule = async (id) => {
	const { data } = await axiosInstance.delete(`${BASE}/rules/${id}`);
	return data;
};

export const tryPigeonRule = async ({ id, limit, apply }) => {
	const { data } = await axiosInstance.post(`${BASE}/rules/${id}/try`, {
		limit,
		apply: !!apply,
	});
	return data;
};

export const fetchPigeonRuleRuns = async (id) => {
	const { data } = await axiosInstance.get(`${BASE}/rules/${id}/runs`);
	return data;
};

// ── Settings and connections ────────────────────────────────────────────────

export const fetchPigeonSettings = async () => {
	const { data } = await axiosInstance.get(`${BASE}/settings`);
	return data;
};

export const setPigeonSettings = async (payload) => {
	const { data } = await axiosInstance.put(`${BASE}/settings`, payload);
	return data;
};

export const fetchPigeonConnections = async () => {
	const { data } = await axiosInstance.get(`${BASE}/connections`);
	return data;
};

export const disconnectPigeon = async (id) => {
	const { data } = await axiosInstance.delete(`${BASE}/connections/${id}`);
	return data;
};

// A one-time link to connect an account (opened in the browser): { url }.
export const fetchPigeonConnectLink = async (connector) => {
	const { data } = await axiosInstance.post(
		`${BASE}/connections/${connector}/link`,
	);
	return data;
};

// Pairing with a code (WhatsApp's QR), polled while open.
export const fetchPigeonPairing = async (connector) => {
	const { data } = await axiosInstance.get(
		`${BASE}/connections/${connector}/pairing`,
	);
	return data;
};

// ── What Pigeon may tell people (access) ────────────────────────────────────

// The catalogue of what can be told ({ tool, label, gives, levels, has_levels,
// ask_only }), whether telling is paused ({ since, until } | null), the groups
// and who holds what.
export const fetchPigeonAccess = async () => {
	const { data } = await axiosInstance.get(`${BASE}/access`);
	return data;
};

// Pigeon tells nobody anything while paused (until: an end, or until resumed).
export const pausePigeonSharing = async ({ until } = {}) => {
	const { data } = await axiosInstance.put(`${BASE}/access/pause`, {
		until: until ?? null,
	});
	return data;
};

export const resumePigeonSharing = async () => {
	const { data } = await axiosInstance.delete(`${BASE}/access/pause`);
	return data;
};

// What a person holds: { own: [grant], effective: [{ permission, from, target?, … }],
// groups }.
export const fetchPigeonContactAccess = async (id) => {
	const { data } = await axiosInstance.get(`${BASE}/access/contacts/${id}`);
	return data;
};

// Who may be told from one of the user's notes ({ noteId }) or folders
// ({ folder }, the notes in and under it): { target, shareable, holders: [grant,
// with `through` when it comes from a folder above] }.
export const fetchPigeonNoteAccess = async ({ noteId, folder }) => {
	const { data } = await axiosInstance.get(`${BASE}/access/notes`, {
		params: { note_id: noteId, folder },
	});
	return data;
};

// A permission for a person, a chat or a group: { contact_id | conversation_id |
// group_id, permission, note_id | folder (Notes: what it is on), until? }.
export const grantPigeonAccess = async (input) => {
	const { data } = await axiosInstance.post(`${BASE}/access/grants`, input);
	return data;
};

export const revokePigeonAccess = async (id) => {
	const { data } = await axiosInstance.delete(`${BASE}/access/grants/${id}`);
	return data;
};

// access: groups, what a chat holds, what Pigeon knows about you, what was told.
// A group: { group, sits_in, groups, people, permissions, effective }.
export const fetchPigeonAccessGroup = async (id) => {
	const { data } = await axiosInstance.get(`${BASE}/access/groups/${id}`);
	return data;
};

// { id?, name?, description? }: a new group, or one's name and description: { group }.
export const savePigeonAccessGroup = async (input) => {
	const { data } = await axiosInstance.put(`${BASE}/access/groups`, input);
	return data;
};

export const deletePigeonAccessGroup = async (id) => {
	const { data } = await axiosInstance.delete(`${BASE}/access/groups/${id}`);
	return data;
};

// The group Jev would put a person in: { suggestion: { group_id, group, p } | null }.
export const fetchPigeonGroupSuggestion = async (id) => {
	const { data } = await axiosInstance.get(
		`${BASE}/access/contacts/${id}/suggest`,
	);
	return data;
};

// What Pigeon knows about you now (your place…): { facts }.
export const fetchPigeonFacts = async () => {
	const { data } = await axiosInstance.get(`${BASE}/facts`);
	return data;
};

export const deletePigeonFact = async (id) => {
	const { data } = await axiosInstance.delete(`${BASE}/facts/${id}`);
	return data;
};

// The replies that used something, newest first: { uses: [{ action_id,
// conversation_id, who, status, at, text, used }] }. params: { contact_id?,
// conversation_id?, limit? }
export const fetchPigeonUses = async (params = {}) => {
	const { data } = await axiosInstance.get(`${BASE}/access/uses`, { params });
	return data;
};

// What a permission would have done with its holder's past messages (Jev reads
// them: slow): { checked, answered, asked, messages: [{ who, at, text, p, would }] }.
export const tryPigeonAccess = async (input) => {
	const { data } = await axiosInstance.post(`${BASE}/access/try`, input, {
		timeout: 90000,
	});
	return data;
};

// A reply of Pigeon's told what it shouldn't have: what allowed it asks again.
export const markPigeonReplyWrong = async ({ actionId, tool }) => {
	const { data } = await axiosInstance.post(
		`${BASE}/actions/${actionId}/wrong`,
		{ tool: tool ?? null },
	);
	return data;
};
