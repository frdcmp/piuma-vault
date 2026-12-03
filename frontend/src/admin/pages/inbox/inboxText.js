// Words the Inbox shows for Pigeon's values: channels, switches, statuses.

export const CHANNELS = {
	whatsapp: { label: "WhatsApp", tone: "success" },
	line: { label: "LINE", tone: "accent" },
	instagram: { label: "Instagram", tone: "violet" },
	gmail: { label: "Gmail", tone: "danger" },
	telegram: { label: "Telegram", tone: "info" },
	vault: { label: "Vault", tone: "accent" },
	console: { label: "Console", tone: "muted" },
};

export const channelLabel = (id) => CHANNELS[id]?.label ?? id;
export const channelTone = (id) => CHANNELS[id]?.tone ?? "muted";

// A person's accounts on one channel, as [{ key, threads, label }], newest
// first like `threads`. On WhatsApp and Instagram a thread is one of their
// accounts (a number, a LID, one of their Instagrams), named by its name, or
// its number when that name is shared or missing. On Gmail a thread is one
// email's, so the accounts are our mailboxes (`mailbox(connectionId)`, which
// picks where a mail goes out), each holding its threads.
export const accountsOf = (threads, connector, mailbox) => {
	const out = [];
	for (const t of threads) {
		if (t.connector !== connector) continue;
		const key = connector === "gmail" ? `m${t.connection_id}` : t.id;
		const had = out.find((a) => a.key === key);
		if (had) had.threads.push(t);
		else out.push({ key, threads: [t] });
	}
	const titles = out.map((a) => (a.threads[0].title ?? "").trim());
	for (const [i, a] of out.entries()) {
		const t = a.threads[0];
		if (connector === "gmail") {
			a.label = mailbox(t.connection_id) || titles[i];
			continue;
		}
		const [local, tail = ""] = (t.external_id ?? "").split("@");
		const handle = tail === "lid" ? `${local}@lid` : local;
		const shared = titles.filter((x) => x && x === titles[i]).length > 1;
		a.label = (titles[i] && !shared ? titles[i] : handle) || titles[i];
	}
	return out;
};

// What Pigeon may do on its own: a policy (recording, organizing).
export const POLICY_OPTIONS = [
	{ value: "off", label: "Off" },
	{ value: "ask", label: "Ask" },
	{ value: "auto", label: "Auto" },
];

// Replies: smart answers on its own when there's nothing to decide, auto always.
export const REPLY_OPTIONS = [
	{ value: "off", label: "Off" },
	{ value: "ask", label: "Ask" },
	{ value: "smart", label: "Smart" },
	{ value: "auto", label: "Auto" },
];

// Replies that go on their own (the pill in a chat's bar).
export const ON_ITS_OWN = ["smart", "auto"];

// How a new message reaches the phone.
export const ALERT_OPTIONS = [
	{ value: "all", label: "All" },
	{ value: "smart", label: "Smart" },
	{ value: "quiet", label: "Quiet" },
	{ value: "off", label: "Off" },
];

export const ALERT_HINT = {
	all: "every message rings",
	smart: "rings when it needs you, the rest arrive silently",
	quiet: "everything arrives silently",
	off: "no pushes",
};

// The scope's own value, or "inherit" (follow the person's, then the default).
export const withInherit = (options, inherited) => [
	{ value: "inherit", label: `Default (${inherited})` },
	...options,
];

export const initials = (name) =>
	(name || "")
		.split(/\s+/)
		// each word's first letter or digit: "(ขุนทอง)" gives ข, an emoji nothing
		.map((w) => w.match(/[\p{L}\p{N}]/u)?.[0])
		.filter(Boolean)
		.slice(0, 2)
		.map((c) => c.toUpperCase())
		.join("") || "?";

// A message's attachments, as labels: a file's own ("image", "voice message"),
// what isn't a file in words ("location: …"), an old Instagram one's type.
export const mediaLabels = (media) =>
	(Array.isArray(media) ? media : [])
		.map((m) => (typeof m === "string" ? m : (m?.label ?? m?.type)))
		.filter(Boolean);

// A message's files (kept in the vault's storage): { id, kind, mime, name,
// size, seconds, status, url, thumb_url }.
export const mediaFiles = (media) =>
	(Array.isArray(media) ? media : []).filter((m) => m?.id && m?.kind);

const isLink = (m) =>
	!(m?.id && m?.kind) && typeof m?.payload?.url === "string";

const LINK_NAMES = {
	ig_reel: "Reel",
	share: "Post",
	ig_post: "Post",
	story_mention: "Story",
	reel: "Reel",
};

// What's shared as a link (an Instagram reel, post or story): { url, title,
// name }, opened with a click.
export const mediaLinks = (media) =>
	(Array.isArray(media) ? media : []).filter(isLink).map((m) => ({
		url: m.payload.url,
		title: m.payload.title?.trim() || null,
		name: LINK_NAMES[m.type] ?? "Link",
	}));

// What isn't a file nor a link, in words (a location, a contact, a poll, an
// old message's "image" from before files were kept).
export const mediaWords = (media) =>
	(Array.isArray(media) ? media : [])
		.filter((m) => !(m?.id && m?.kind) && !isLink(m))
		.map((m) => (typeof m === "string" ? m : m?.type))
		.filter(Boolean);

// A place a message carries (`item.place`: { lat, lon, name }) or a draft will
// (`card.data.place`: { lat, lon, address, at }): where it opens on a map, and
// its point in words.
export const placeUrl = (p) =>
	`https://www.google.com/maps/search/?api=1&query=${p.lat},${p.lon}`;
export const placePoint = (p) =>
	`${Number(p.lat).toFixed(5)}, ${Number(p.lon).toFixed(5)}`;

// The words that stand for a place ("location: …"): the place itself shows.
export const isPlaceWord = (m) => /^(live )?location:/.test(m);

// A message's reactions grouped by emoji: [{ emoji, count, who: [names] }],
// "You" for the user's own. `senders`: handle → { name, slug }.
export const reactionGroups = (reactions, senders) => {
	const groups = new Map();
	for (const [who, r] of Object.entries(reactions ?? {})) {
		if (!r?.emoji) continue;
		const name = r.me
			? "You"
			: senders?.[who]?.name ||
				(senders?.[who]?.slug && `@${senders[who].slug}`) ||
				r.name ||
				who;
		const g = groups.get(r.emoji) ?? { emoji: r.emoji, count: 0, who: [] };
		g.count += 1;
		g.who.push(name);
		groups.set(r.emoji, g);
	}
	return [...groups.values()];
};

export const fileSize = (n) =>
	!n
		? ""
		: n < 1024 * 1024
			? `${Math.max(1, Math.round(n / 1024))} KB`
			: `${(n / 1024 / 1024).toFixed(1)} MB`;

export const duration = (s) =>
	s
		? `${Math.floor(s / 60)}:${String(Math.round(s % 60)).padStart(2, "0")}`
		: "";

// A message's words without the "[image]" lines that stand in for its media
// (the media's own tags say it already), nor the one for its place (`place`:
// the message carries one, shown as itself).
export const bodyText = (body, media, place) => {
	const labels = new Set(mediaLabels(media).map((m) => `[${m}]`));
	if ((!labels.size && !place) || !body) return body;
	return body
		.split("\n")
		.filter((line) => {
			const l = line.trim();
			return !(
				labels.has(l) ||
				(place && l.endsWith("]") && isPlaceWord(l.slice(1)))
			);
		})
		.join("\n")
		.trim();
};

// A message's words with who it tags (`mentions`: [{ name, phone, me }], the
// words have "@<name>" where each is) as parts of their own:
// [{ text, at }, { text, at, mention }, …], in order.
export const tagParts = (text, mentions) => {
	const tags = (mentions ?? [])
		.filter((m) => m?.name)
		// "@Anna Rossi" before "@Anna"
		.sort((a, b) => b.name.length - a.name.length);
	if (!tags.length || !text) return [{ text, at: 0 }];
	const out = [];
	let from = 0;
	let i = text.indexOf("@");
	while (i !== -1) {
		const tag = tags.find((m) => text.startsWith(m.name, i + 1));
		if (tag) {
			if (i > from) out.push({ text: text.slice(from, i), at: from });
			out.push({ text: `@${tag.name}`, at: i, mention: tag });
			from = i + 1 + tag.name.length;
		}
		i = text.indexOf("@", tag ? from : i + 1);
	}
	if (from < text.length) out.push({ text: text.slice(from), at: from });
	return out;
};

// Who wrote a message in a group: the person Pigeon knows, by name or @slug,
// else the name the channel gave, else their number.
export const senderLabel = (item, senders) => {
	const known = senders?.[item.sender];
	return (
		known?.name ||
		(known?.slug ? `@${known.slug}` : null) ||
		item.sender_name ||
		item.sender
	);
};

export const errorText = (e) =>
	e?.response?.data?.error || e?.message || "Something went wrong";

// What Pigeon may tell people. "Place · City", or the tool alone when it has
// no levels (a permission, or one use of it in a reply).
export const permissionLabel = (p) =>
	p?.has_levels && p.level_label ? `${p.label} · ${p.level_label}` : p?.label;

// "Place · City (from Friends)": what a reply uses, and where the leave comes from.
export const usesLine = (used) =>
	(used ?? [])
		.map((u) =>
			u.via ? `${permissionLabel(u)} (${u.via})` : permissionLabel(u),
		)
		.join(", ");

// How sure Jev was, 0..1, as "82%".
export const percent = (p) =>
	typeof p === "number" ? `${Math.round(p * 100)}%` : "";

// What each switch value does, for the ⓘ next to a switch.
export const SWITCH_INFO = {
	reply: {
		title: "Pigeon's replies",
		rows: [
			{
				label: "Default",
				text: "Follows the wider setting: the person's own, else the Inbox's default (Settings). The value in brackets is the one in force.",
			},
			{
				label: "Off",
				text: "Pigeon doesn't write replies by itself. You write yours, or press ✍ and it drafts one for you.",
			},
			{
				label: "Ask",
				text: "When a reply is due, Pigeon writes it and leaves it as a card. Nothing goes out until you press Send; you can change it or drop it.",
			},
			{
				label: "Smart",
				text: "Pigeon sends a reply itself when there's nothing in it for you to decide. Anything else (a plan, money, a yes or no, something only you know) waits for you as a card.",
			},
			{
				label: "Auto",
				text: "They always get a reply, like from a personal assistant. What's yours to decide, Pigeon doesn't: it answers that you'll let them know, then gives you a card to decide (a draft, a question, a task or an event to confirm). When they ask if it's really you, it still waits for you. With Auto switched off in Settings, Smart and Auto ask instead.",
			},
		],
	},
	alerts: {
		title: "Alerts",
		rows: [
			{
				label: "Default",
				text: "Follows the wider setting: the person's own, else the Inbox's default (Settings). The value in brackets is the one in force.",
			},
			{
				label: "All",
				text: "Every message they send rings your phone, and so does every card.",
			},
			{
				label: "Smart",
				text: "Their messages arrive silently; a card (a draft, a question, something waiting on you) rings.",
			},
			{
				label: "Quiet",
				text: "Everything arrives silently: messages and cards are on the phone, without a sound.",
			},
			{
				label: "Off",
				text: "Nothing reaches the phone; it all waits in the Inbox.",
			},
		],
		foot: "Something urgent (someone in trouble, something that can't wait) rings whatever the switch says.",
	},
};
