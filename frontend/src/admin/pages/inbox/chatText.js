// A chat's own words, as on the phone (pigeon-mobile util/inbox.js and
// util/urls.js): places, media labels, quotes, reactions and links.

import { mediaFiles } from "./inboxText";

// A place sent on WhatsApp, in the bridge's words: "location: <its name, if
// it has one> <latitude>,<longitude>" ("live location: …" while it's shared live).
const PLACE =
	/^(?:live )?location:\s*(.*?)\s*(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?)$/;
const placeOf = (m) => (typeof m === "string" ? m.match(PLACE) : null);

// The places a message shares: { name, lat, lng }, opened on the map with a
// click. `place`: the one the vault read from its words ({ name, lat, lon }),
// for a message whose media doesn't say it.
export const mediaPlaces = (media, place) => {
	const places = (Array.isArray(media) ? media : [])
		.map(placeOf)
		.filter(Boolean)
		.map(([, name, lat, lng]) => ({ name: name || null, lat, lng }));
	return places.length || !place
		? places
		: [{ name: place.name || null, lat: place.lat, lng: place.lon }];
};

const isFile = (m) => !!(m?.id && m?.kind);
const isLink = (m) => !isFile(m) && typeof m?.payload?.url === "string";

// What isn't a file, a link nor a place, in words (a contact, a poll, an old
// message's "image" from before files were kept).
export const mediaWords = (media) =>
	(Array.isArray(media) ? media : [])
		.filter((m) => !isFile(m) && !isLink(m) && !placeOf(m))
		.map((m) => (typeof m === "string" ? m : m?.type))
		.filter(Boolean);

// A label in a message's words ("image", "document: plan.pdf", "ig_reel") as
// what's shown for it: an icon's name (./LabelIcon), its words, and the
// word for several.
const LABELS = {
	image: ["camera", "Photo", "photos"],
	video: ["video", "Video", "videos"],
	ig_reel: ["reel", "Reel", "reels"],
	reel: ["reel", "Reel", "reels"],
	"voice message": ["mic", "Voice message", "voice messages"],
	audio: ["mic", "Audio", "audios"],
	sticker: ["sticker", "Sticker", "stickers"],
	document: ["file", "Document", "documents"],
	file: ["file", "File", "files"],
	contact: ["person", "Contact", "contacts"],
	location: ["pin", "Location", "locations"],
	poll: ["poll", "Poll", "polls"],
	share: ["open", "Post", "posts"],
	ig_post: ["open", "Post", "posts"],
	story_mention: ["sparkle", "Story", "stories"],
	story: ["sparkle", "Story", "stories"],
	attachment: ["file", "Attachment", "attachments"],
	fallback: ["file", "Attachment", "attachments"],
	template: ["file", "Attachment", "attachments"],
};
// whose label carries its own words: a document's name, a contact's, a poll's question
const NAMED = new Set(["document", "contact", "poll"]);
const COORDS = /\s*-?\d+(?:\.\d+)?,\s*-?\d+(?:\.\d+)?$/;

export const labelOf = (label) => {
	const [, kind, detail] = String(label).match(/^([^:]*)(?::\s*(.*))?$/s);
	const k = kind.trim();
	const known = LABELS[k];
	// a kind Pigeon doesn't know yet ("ig_story"): its name, as words
	const word = k.replace(/^ig_/, "").replaceAll("_", " ");
	const [icon, one, many] = known ?? [
		"file",
		word.charAt(0).toUpperCase() + word.slice(1),
		null,
	];
	const own =
		k === "location"
			? detail?.replace(COORDS, "").trim()
			: NAMED.has(k)
				? detail?.trim()
				: null;
	return { kind: k, icon, text: own || one, many, known: !!known };
};

// A message's words in one line: { icon, text }. Its words when it has some,
// else what it carries ("Photo", "2 photos", a document's name), with the icon
// of the first thing it carries; no icon for plain words.
const LABEL = /\[([a-z_ ]+(?::[^\]]*)?)(?:\]|…$)/g;
export const previewOf = (preview) => {
	if (!preview) return { text: preview };
	const found = [];
	const words = preview
		.replace(LABEL, (all, label) => {
			const l = labelOf(label);
			// only what Pigeon writes itself: "[lol]" in someone's words stays as they wrote it
			if (
				!l.known &&
				!(all === preview.trim() && /^[a-z]+(_[a-z]+)+$/.test(label))
			)
				return all;
			found.push(l);
			return " ";
		})
		.replace(/\s+/g, " ")
		.trim();
	if (!found.length) return { text: preview };
	const [first] = found;
	if (words) return { icon: first.icon, text: words };
	if (found.length === 1) return { icon: first.icon, text: first.text };
	const same = first.many && found.every((l) => l.kind === first.kind);
	return {
		icon: first.icon,
		text: same
			? `${found.length} ${first.many}`
			: found.map((l) => l.text).join(", "),
	};
};

// The picture a quote shows: a photo's own, a video's first frame.
export const pictureOf = (media) => {
	const f = mediaFiles(media).find(
		(m) =>
			m.status === "stored" &&
			(m.thumb_url || m.kind === "image" || m.kind === "sticker"),
	);
	return f ? (f.thumb_url ?? f.url) : null;
};

// The emoji you can put on a message, by its channel: WhatsApp any (these
// first, a field for the rest), Instagram only the heart; elsewhere none (null).
const QUICK = ["👍", "❤️", "😂", "😮", "😢", "🙏"];
export const reactionsOn = (connector) =>
	connector === "whatsapp"
		? { quick: QUICK, any: true }
		: connector === "instagram"
			? { quick: ["❤️"], any: false }
			: null;

// Whether a reply can answer one message there (the channel's own quote).
export const repliesOn = (connector) =>
	connector === "whatsapp" || connector === "instagram";

// A message as what an answer to it shows of it (the vault's `quote` of an
// item): { id, mine, sender, sender_name, body, media }.
export const quoteOf = (item) => ({
	id: item.id,
	mine: item.direction === "out",
	sender: item.sender ?? null,
	sender_name: item.sender_name ?? null,
	body: item.body ?? "",
	media: item.media ?? [],
});

// The web addresses in a message's words: [{ text, at }, { text, url, at }, …]
// in order (at: where it starts). "https://…" and "www.…"; the sentence's
// closing mark after one isn't part of it (".", ",", "!", a ")" that closes
// nothing in it).
const URL_RE = /\b(?:https?:\/\/|www\.)[^\s<>"]+/gi;
const TRAILING = /[.,;:!?'"’”*_)\]]+$/;

const trimmed = (s) => {
	const m = s.match(TRAILING);
	if (!m) return s;
	const cut = s.length - m[0].length;
	// a ")" stays when the address opened one: …/Rome_(city)
	const head = s.slice(0, cut);
	const opens = (head.match(/\(/g) ?? []).length;
	const closes = (head.match(/\)/g) ?? []).length;
	return m[0].startsWith(")") && opens > closes ? s.slice(0, cut + 1) : head;
};

const urlParts = (text) => {
	const out = [];
	let at = 0;
	for (const m of text.matchAll(URL_RE)) {
		const u = trimmed(m[0]);
		if (!u.includes(".", u.startsWith("www.") ? 4 : 8)) continue;
		if (m.index > at) out.push({ text: text.slice(at, m.index), at });
		out.push({
			at: m.index,
			text: u,
			url: u.startsWith("www.") ? `https://${u}` : u,
		});
		at = m.index + u.length;
	}
	if (at < text.length) out.push({ text: text.slice(at), at });
	return out;
};

// A message's words as parts: its web addresses ({ text, at, url }), who it
// tags (`mentions`: [{ name, phone, me }], the words have "@<name>" where each
// is: { text, at, mention }) and the rest ({ text, at }), in order.
export const linkParts = (text, mentions) => {
	const parts = urlParts(text ?? "");
	const tags = (mentions ?? [])
		.filter((m) => m?.name)
		// "@Anna Rossi" before "@Anna"
		.sort((a, b) => b.name.length - a.name.length);
	if (!tags.length) return parts;
	const out = [];
	for (const p of parts) {
		if (p.url) {
			out.push(p);
			continue;
		}
		let from = 0;
		let i = p.text.indexOf("@");
		while (i !== -1) {
			const tag = tags.find((m) => p.text.startsWith(m.name, i + 1));
			if (tag) {
				if (i > from)
					out.push({ text: p.text.slice(from, i), at: p.at + from });
				out.push({ text: `@${tag.name}`, at: p.at + i, mention: tag });
				from = i + 1 + tag.name.length;
			}
			i = p.text.indexOf("@", tag ? from : i + 1);
		}
		if (from < p.text.length)
			out.push({ text: p.text.slice(from), at: p.at + from });
	}
	return out;
};

// The channel a person's chat opens on, when they write on several: the one
// they last wrote on. "": every channel (one only, or nothing known yet).
export const firstChannel = (threads) => {
	const list = threads ?? [];
	if (new Set(list.map((t) => t.connector)).size < 2) return "";
	const last = [...list]
		.filter((t) => t.last_in_at)
		.sort((a, b) => new Date(b.last_in_at) - new Date(a.last_in_at))[0];
	return last?.connector ?? "";
};
