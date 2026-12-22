import {
	ArrowLeftOutlined,
	CheckOutlined,
	CloseOutlined,
	SearchOutlined,
} from "@ant-design/icons";
import { useEffect, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import {
	PvAvatar,
	PvButton,
	PvDrawer,
	PvEmpty,
	PvField,
	PvIconButton,
	PvInput,
	PvSegmented,
	PvSelect,
	PvSpin,
	PvTable,
	PvTag,
	PvTextarea,
	pvConfirm,
	pvMessage,
} from "@/ui";
import {
	useCreateNote,
	useJudgePigeonFact,
	useMergePigeonContacts,
	usePigeonContact,
	usePigeonContactAccess,
	usePigeonContacts,
	usePigeonSettings,
	useRevokePigeonAccess,
	useSetPigeonContact,
	useSetPigeonContactNote,
	useSetPigeonContactSwitches,
} from "../../../queries";
import { timeAgo } from "../../../utils/dateTime";
import {
	ALERT_OPTIONS,
	channelLabel,
	errorText,
	initials,
	REPLY_OPTIONS,
	withInherit,
} from "./inboxText";
import SwitchInfo from "./SwitchInfo";

// What Pigeon knows about them: facts it learnt from their conversations, in the
// vault's memory. A search, a chip per kind (and the guesses), then the facts,
// the first few until "Show all". A guess (pending) waits for a yes; any can be
// dropped.
const FACT_KINDS = {
	who: "Who they are",
	fact: "Facts",
	preference: "Preferences",
	goal: "Open between you",
};
const FEW = 8;

function TheirFacts({ id, facts }) {
	const judge = useJudgePigeonFact();
	const [q, setQ] = useState("");
	const [kind, setKind] = useState("all");
	const [all, setAll] = useState(false);
	if (!facts.length) return null;
	const act = (factId, verdict) =>
		judge.mutate(
			{ id, factId, verdict },
			{ onError: (e) => pvMessage.error(errorText(e)) },
		);
	const kindOf = (f) => f.category ?? "fact";
	const kinds = Object.keys(FACT_KINDS);
	const guesses = facts.filter((f) => f.status === "pending").length;
	const chips = [
		{ value: "all", label: `All ${facts.length}` },
		...(guesses ? [{ value: "guess", label: `Guesses ${guesses}` }] : []),
		...kinds
			.map((k) => [k, facts.filter((f) => kindOf(f) === k).length])
			.filter(([, n]) => n)
			.map(([k, n]) => ({ value: k, label: `${FACT_KINDS[k]} ${n}` })),
	];
	const words = q.trim().toLowerCase();
	const order = (f) => kinds.indexOf(kindOf(f));
	const found = facts
		.filter((f) =>
			kind === "all"
				? true
				: kind === "guess"
					? f.status === "pending"
					: kindOf(f) === kind,
		)
		.filter((f) => !words || f.content.toLowerCase().includes(words))
		.sort((a, b) => order(a) - order(b));
	const shown = all || words ? found : found.slice(0, FEW);
	const busy = (f) => judge.isPending && judge.variables?.factId === f.id;
	return (
		<PvField
			label="What Pigeon knows"
			as="div"
			hint="From your conversations. A guess waits for your yes; what's open goes by itself once it stops coming up."
		>
			<div className="inbox-contact-facts">
				{facts.length > FEW ? (
					<PvInput
						size="sm"
						value={q}
						onChange={(e) => setQ(e.target.value)}
						placeholder="Search what Pigeon knows"
						aria-label="Search what Pigeon knows"
						prefix={<SearchOutlined />}
						suffix={null}
					/>
				) : null}
				{chips.length > 2 ? (
					<div className="inbox-person-chips">
						{chips.map((o) => (
							<PvTag
								key={o.value}
								color={kind === o.value ? "var(--vp-accent)" : undefined}
								aria-pressed={kind === o.value}
								onClick={() => setKind(o.value)}
							>
								{o.label}
							</PvTag>
						))}
					</div>
				) : null}
				<div>
					{shown.map((f, i) => {
						// a kind's name above its first fact, when the list mixes them
						const head =
							(kind === "all" || kind === "guess") &&
							(i === 0 || kindOf(shown[i - 1]) !== kindOf(f))
								? FACT_KINDS[kindOf(f)]
								: null;
						return (
							<div key={f.id}>
								{head ? (
									<div className="inbox-contact-facts-head">{head}</div>
								) : null}
								<div
									className={`inbox-contact-fact${f.status === "pending" ? " is-guess" : ""}`}
								>
									<span className="inbox-contact-fact-text">
										{f.status === "pending" ? (
											<span className="inbox-contact-fact-mark" title="A guess">
												?
											</span>
										) : null}
										{f.content}
									</span>
									<span className="inbox-contact-fact-actions">
										{f.status === "pending" ? (
											<PvIconButton
												size="sm"
												variant="ghost"
												icon={<CheckOutlined />}
												label="Yes, that's right"
												disabled={busy(f)}
												onClick={() => act(f.id, "confirm")}
											/>
										) : null}
										<PvIconButton
											size="sm"
											variant="ghost-danger"
											icon={<CloseOutlined />}
											label="Not true"
											disabled={busy(f)}
											onClick={() => act(f.id, "reject")}
										/>
									</span>
								</div>
							</div>
						);
					})}
					{words && !found.length ? (
						<span className="inbox-muted">Nothing matches.</span>
					) : null}
				</div>
				{!words && found.length > FEW ? (
					<PvButton size="sm" variant="text" onClick={() => setAll(!all)}>
						{all ? "Show fewer" : `Show all ${found.length}`}
					</PvButton>
				) : null}
			</div>
		</PvField>
	);
}

// How you write to them on one channel: three lines until opened, and its note
// in the vault, where it's changed.
function Way({ channel, text, note }) {
	const [open, setOpen] = useState(false);
	return (
		<div className="inbox-person-way">
			<div className="inbox-person-way-head">
				<span>{channelLabel(channel)}</span>
				{note ? <Link to={`/notes/${note}`}>Open its note</Link> : null}
			</div>
			<div className={`inbox-person-way-text${open ? " is-open" : ""}`}>
				{text}
			</div>
			{text.length > 160 ? (
				<PvButton size="sm" variant="text" onClick={() => setOpen(!open)}>
					{open ? "Show less" : "Show all"}
				</PvButton>
			) : null}
		</div>
	);
}

// The notes and folders Pigeon may answer a person from (their own, and what
// their groups hold); their own can be taken away here. Given from a note's or
// a folder's menu in Notes ("Pigeon can tell…"), or in the app.
function TheirNotes({ id }) {
	const { data } = usePigeonContactAccess(id);
	const revoke = useRevokePigeonAccess();
	const held = (data?.effective ?? []).filter((e) => e.target);
	if (!held.length) return null;
	return (
		<PvField label="Pigeon can tell them from" as="div">
			<ul className="inbox-contact-notes">
				{held.map((e) => (
					<li key={e.grant_id}>
						{e.target.kind === "note" ? (
							<Link to={`/notes/${e.target.note_id}`}>
								{e.target.title || "Untitled"}
							</Link>
						) : (
							<span>{e.target.folder}</span>
						)}
						<span className="inbox-muted">
							{e.mode === "auto" ? "Auto" : "Ask me"}
							{e.target.trashed ? " · in the trash" : ""}
							{e.from === "direct" ? "" : ` · ${e.origin}`}
						</span>
						{e.from === "direct" ? (
							<PvButton
								size="sm"
								variant="text"
								disabled={revoke.isPending}
								onClick={() =>
									revoke.mutate(e.grant_id, {
										onError: (err) => pvMessage.error(errorText(err)),
									})
								}
							>
								Take away
							</PvButton>
						) : null}
					</li>
				))}
			</ul>
		</PvField>
	);
}

// The user's own notes on them that Pigeon reads before writing to them: those
// in their folder of the vault (newest first, as many as fit), never quoted. A
// new one is made in that folder and opened.
function ReadNotes({ folder, notes }) {
	const create = useCreateNote();
	const navigate = useNavigate();
	const onNew = () =>
		create.mutate(
			{ title: "Untitled", content: "", tags: [], folder },
			{
				onSuccess: (n) => navigate(`/notes/${n.id}`),
				onError: (e) => pvMessage.error(errorText(e)),
			},
		);
	return (
		<PvField
			label="Notes Pigeon reads"
			as="div"
			hint="Pigeon reads the notes in this folder before writing to them; it never quotes them."
		>
			<div className="inbox-person-read">
				<span className="inbox-muted">{folder}</span>
				{notes.length ? (
					<ul className="inbox-contact-notes">
						{notes.map((n) => (
							<li key={n.id}>
								<Link to={`/notes/${n.id}`}>{n.title || "Untitled"}</Link>
								<span className="inbox-muted">
									{timeAgo(n.updated_at)}
									{n.cut ? " · only its start" : ""}
								</span>
							</li>
						))}
					</ul>
				) : (
					<span className="inbox-muted">None yet.</span>
				)}
				<PvButton size="sm" loading={create.isPending} onClick={onNew}>
					+ New note
				</PvButton>
			</div>
		</PvField>
	);
}

// Where they write from, and another place added by hand (their other email,
// their number before they ever wrote). One that's already someone else's is
// refused: that's the same person twice, merged below. Its ✕ takes it away.
const PLACES = [
	{ value: "whatsapp", label: "WhatsApp", hint: "+39 333 123 4567" },
	{ value: "instagram", label: "Instagram", hint: "@username" },
	{ value: "gmail", label: "Email", hint: "name@example.com" },
];

function Where({ id, who, handles }) {
	const add = useSetPigeonContact();
	const remove = useSetPigeonContact();
	const [adding, setAdding] = useState(false);
	const [channel, setChannel] = useState("whatsapp");
	const [value, setValue] = useState("");
	const place = PLACES.find((p) => p.value === channel);
	const fail = (e) => pvMessage.error(errorText(e));
	const onAdd = () =>
		add.mutate(
			{ contact_id: id, add_handles: [{ channel, handle: value.trim() }] },
			{
				onSuccess: () => {
					setValue("");
					setAdding(false);
					pvMessage.success(`Added to ${who}`);
				},
				onError: fail,
			},
		);
	const onRemove = async (h) => {
		const ok = await pvConfirm({
			title: `Take ${h.handle} away from ${who}?`,
			content:
				"Pigeon stops knowing it as theirs: who writes from it next is someone new. Their chats stay.",
			okText: "Take away",
			danger: true,
		});
		if (!ok) return;
		remove.mutate(
			{
				contact_id: id,
				remove_handles: [{ channel: h.channel, handle: h.handle }],
			},
			{ onError: fail },
		);
	};
	return (
		<PvField label="Where they write from" as="div">
			<div className="inbox-person-where">
				<div className="inbox-contact-handles">
					{handles.map((h) => (
						<PvTag
							key={`${h.channel}:${h.handle}`}
							title={
								h.shown_as && h.shown_as !== h.handle ? h.handle : undefined
							}
							// only the channels a place can be added on are taken away here
							onRemove={
								PLACES.some((p) => p.value === h.channel) && !remove.isPending
									? () => onRemove(h)
									: undefined
							}
							removeLabel={`Take ${h.handle} away`}
						>
							{channelLabel(h.channel)} · {h.shown_as || h.handle}
						</PvTag>
					))}
				</div>
				{adding ? (
					<div className="inbox-person-add">
						<PvSelect
							size="sm"
							value={channel}
							onChange={setChannel}
							options={PLACES.map(({ value, label }) => ({ value, label }))}
						/>
						<PvInput
							size="sm"
							value={value}
							onChange={(e) => setValue(e.target.value)}
							onKeyDown={(e) => {
								if (e.key === "Enter" && value.trim()) onAdd();
							}}
							placeholder={place.hint}
							aria-label="Their address"
							autoFocus
						/>
						<PvButton
							size="sm"
							variant="primary"
							loading={add.isPending}
							disabled={!value.trim()}
							onClick={onAdd}
						>
							Add
						</PvButton>
						<PvButton
							size="sm"
							variant="text"
							disabled={add.isPending}
							onClick={() => {
								setAdding(false);
								setValue("");
							}}
						>
							Cancel
						</PvButton>
					</div>
				) : (
					<div>
						<PvButton size="sm" onClick={() => setAdding(true)}>
							+ Add another
						</PvButton>
					</div>
				)}
			</div>
		</PvField>
	);
}

// Someone else who is this person (their email, and their WhatsApp as
// another): found by a search, and on a yes this one merges into them (the one
// picked stays, with its name). onMerged(the one kept).
function SamePerson({ id, who, onMerged }) {
	const [raw, setRaw] = useState("");
	const [q, setQ] = useState("");
	useEffect(() => {
		const t = setTimeout(() => setQ(raw.trim()), 250);
		return () => clearTimeout(t);
	}, [raw]);
	const found = usePigeonContacts(q);
	const merge = useMergePigeonContacts();
	const [going, setGoing] = useState(null);
	const name = (p) => p.name || p.slug || "Someone";
	const list = q ? (found.data ?? []).filter((p) => p.contact_id !== id) : [];
	const onMerge = async (p) => {
		const ok = await pvConfirm({
			title: `Merge ${who} into ${name(p)}?`,
			content: `${who}'s handles, chats and what Pigeon knows move to ${name(p)}, whose name stays; ${who} goes. It can't be undone.`,
			okText: "Merge",
			danger: true,
		});
		if (!ok) return;
		setGoing(p.contact_id);
		merge.mutate(
			{ id: p.contact_id, mergeId: id },
			{
				onSuccess: () => {
					setRaw("");
					setQ("");
					pvMessage.success(`${who} is part of ${name(p)} now`);
					onMerged?.(p.contact_id);
				},
				onError: (e) => pvMessage.error(errorText(e)),
				onSettled: () => setGoing(null),
			},
		);
	};
	return (
		<PvField
			label="The same person as"
			as="div"
			hint={`Pick who they also are (e.g. their email and their WhatsApp): ${who}'s handles, chats and what Pigeon knows move to them, and ${who} goes.`}
		>
			<div className="inbox-person-merge">
				<PvInput
					size="sm"
					value={raw}
					onChange={(e) => setRaw(e.target.value)}
					placeholder="Find them: a name, a number, an email"
					aria-label="Find who they also are"
					prefix={<SearchOutlined />}
					suffix={null}
				/>
				{list.length ? (
					<ul className="inbox-contact-notes">
						{list.slice(0, 6).map((p) => {
							const handles = p.handles ?? [];
							const about = [
								p.name && p.slug,
								p.relationship,
								handles
									.slice(0, 2)
									.map((h) => h.shown_as || h.handle)
									.join(", "),
							]
								.filter(Boolean)
								.join(" · ");
							return (
								<li key={p.contact_id}>
									<span className="inbox-person-cell" title={about}>
										<PvAvatar
											size={24}
											src={p.avatar ?? undefined}
											className="inbox-avatar"
										>
											{initials(name(p))}
										</PvAvatar>
										<span className="inbox-person-match">
											{name(p)}
											{about ? (
												<span className="inbox-muted"> · {about}</span>
											) : null}
										</span>
									</span>
									<PvButton
										size="sm"
										variant="danger"
										disabled={merge.isPending}
										loading={going === p.contact_id}
										onClick={() => onMerge(p)}
									>
										Merge
									</PvButton>
								</li>
							);
						})}
					</ul>
				) : null}
				{q && found.isFetched && !list.length ? (
					<span className="inbox-muted">Nobody else matches.</span>
				) : null}
			</div>
		</PvField>
	);
}

// The details that save together (a switch saves at once).
const FIELDS = ["name", "slug", "relationship", "language", "note"];

const formOf = (c) => ({
	name: c?.name ?? "",
	slug: (c?.slug ?? "").replace(/^@/, ""),
	relationship: c?.relationship ?? "",
	language: c?.language ?? "",
	note: c?.note ?? "",
});

// One person: where they write from, who they are, your instructions for
// Pigeon with them, the notes it reads on them, their switches, what Pigeon
// knows and how you write to them; merge them into who they also are (the one
// picked stays). onOpen(id): another person in the drawer.
export function ContactDrawer({ id, onClose, onOpen }) {
	const { data: c, isLoading, error } = usePigeonContact(id);
	const { data: settings } = usePigeonSettings();
	const save = useSetPigeonContact();
	const saveNote = useSetPigeonContactNote();
	const switches = useSetPigeonContactSwitches();
	const [form, setForm] = useState(null);
	// the form follows what the vault has until it's changed here (for whom it
	// was changed: another person's starts untouched)
	const [touchedId, setTouchedId] = useState(null);
	const touched = !!id && touchedId === id;
	// the form is this person's only: none while they load, or once the drawer closes
	useEffect(() => {
		if (!touched) setForm(c ? formOf(c) : null);
	}, [c, touched]);

	const fail = (e) => pvMessage.error(errorText(e));
	const field = (k) => ({
		value: form?.[k] ?? "",
		onChange: (e) => {
			setTouchedId(id);
			setForm((f) => ({ ...f, [k]: e.target.value }));
		},
	});
	const was = formOf(c);
	const dirty = !!form && FIELDS.some((k) => form[k].trim() !== was[k].trim());

	const onSave = async () => {
		try {
			// only what changed goes (an empty field clears it on the vault)
			const changed = ["name", "slug", "relationship", "language"].filter(
				(k) => form[k].trim() !== was[k].trim(),
			);
			if (changed.length)
				await save.mutateAsync({
					contact_id: id,
					...Object.fromEntries(
						changed.map((k) => [
							k,
							k === "slug"
								? form.slug.trim().replace(/^@/, "")
								: form[k].trim(),
						]),
					),
				});
			if (form.note.trim() !== was.note.trim())
				await saveNote.mutateAsync({ id, note: form.note.trim() });
			setTouchedId(null);
			pvMessage.success("Saved");
		} catch (e) {
			fail(e);
		}
	};

	const defaults = settings?.defaults ?? {};
	const who = c?.name || c?.slug || "Someone";
	// how you write to them: [channel, text]
	const ways = Object.entries(c?.styles ?? {}).filter(([, t]) => t);
	return (
		<PvDrawer
			open={!!id}
			onClose={onClose}
			placement="right"
			width={420}
			title={who}
		>
			{error ? (
				<PvEmpty description={errorText(error)} />
			) : isLoading || !form || !c ? (
				<PvSpin block />
			) : (
				<div className="inbox-contact">
					{c.avatar ? (
						<a
							href={c.avatar_photo}
							target="_blank"
							rel="noreferrer"
							className="inbox-contact-photo"
							title="Their photo"
						>
							<PvAvatar size={96} src={c.avatar} className="inbox-avatar" />
						</a>
					) : null}
					<Where id={id} who={who} handles={c.handles ?? []} />
					<PvField label="Name">
						<PvInput {...field("name")} />
					</PvField>
					<PvField
						label="@ in Piuma's chat"
						hint="How you mention them to Piuma: @anna"
					>
						<PvInput {...field("slug")} prefix="@" />
					</PvField>
					<PvField label="Who they are to you">
						<PvInput
							{...field("relationship")}
							placeholder="my sister, the landlord…"
						/>
					</PvField>
					<PvField label="Write to them in">
						<PvInput {...field("language")} placeholder="Italian" />
					</PvField>
					<PvField
						label="Instructions"
						hint="For Pigeon, in every chat with them: how to write, what never to agree to. They come before what it learnt."
					>
						<PvTextarea
							autoSize
							maxHeight={200}
							placeholder="Call him Zio; never mention work"
							{...field("note")}
						/>
					</PvField>
					<PvButton
						variant="primary"
						disabled={!dirty}
						loading={save.isPending || saveNote.isPending}
						onClick={onSave}
					>
						Save
					</PvButton>

					<ReadNotes folder={c.folder} notes={c.notes ?? []} />

					<PvField
						label={
							<>
								Pigeon's replies to them
								<SwitchInfo kind="reply" />
							</>
						}
						as="div"
					>
						<PvSegmented
							size="sm"
							options={withInherit(REPLY_OPTIONS, defaults.reply ?? "ask")}
							value={c.replies_own ?? "inherit"}
							onChange={(v) =>
								switches.mutate({ id, reply: v }, { onError: fail })
							}
						/>
					</PvField>
					<PvField
						label={
							<>
								Alerts
								<SwitchInfo kind="alerts" />
							</>
						}
						as="div"
					>
						<PvSegmented
							size="sm"
							options={withInherit(ALERT_OPTIONS, settings?.alerts ?? "smart")}
							value={c.alerts_own ?? "inherit"}
							onChange={(v) =>
								switches.mutate({ id, alerts: v }, { onError: fail })
							}
						/>
					</PvField>

					<TheirNotes id={id} />

					<TheirFacts key={id} id={id} facts={c.facts ?? []} />
					{ways.length ? (
						<PvField label="How you write to them" as="div">
							<div className="inbox-contact-styles">
								{ways.map(([channel, text]) => (
									<Way
										key={channel}
										channel={channel}
										text={text}
										note={c.style_notes?.[channel]}
									/>
								))}
							</div>
						</PvField>
					) : null}

					<SamePerson
						key={`merge-${id}`}
						id={id}
						who={who}
						onMerged={(kept) => {
							setTouchedId(null);
							// this one is gone: on to the one it went into
							onOpen?.(kept);
						}}
					/>
				</div>
			)}
		</PvDrawer>
	);
}

export default function InboxPeople() {
	const [raw, setRaw] = useState("");
	const [q, setQ] = useState("");
	const [open, setOpen] = useState(null);
	useEffect(() => {
		const t = setTimeout(() => setQ(raw.trim()), 220);
		return () => clearTimeout(t);
	}, [raw]);
	const { data: people = [], isLoading } = usePigeonContacts(q);

	const columns = [
		{
			key: "name",
			title: "Who",
			render: (_v, p) => (
				<span className="inbox-person-cell">
					<PvAvatar
						size={24}
						src={p.avatar ?? undefined}
						className="inbox-avatar"
					>
						{initials(p.name || p.slug)}
					</PvAvatar>
					{p.name || "—"}{" "}
					{p.slug ? <span className="inbox-muted">{p.slug}</span> : null}
				</span>
			),
		},
		{ key: "relationship", title: "To you", dataIndex: "relationship" },
		{
			key: "handles",
			title: "Where",
			render: (_v, p) =>
				[
					...new Set((p.handles ?? []).map((h) => channelLabel(h.channel))),
				].join(", "),
		},
		{ key: "replies", title: "Replies", dataIndex: "replies" },
		{ key: "alerts", title: "Alerts", dataIndex: "alerts" },
	];

	return (
		<section className="inbox-pane">
			<header className="inbox-pane-head">
				<PvIconButton
					to="/inbox"
					icon={<ArrowLeftOutlined />}
					label="Back to the chats"
					className="inbox-back"
				/>
				<h1>People</h1>
				<PvInput
					size="sm"
					value={raw}
					onChange={(e) => setRaw(e.target.value)}
					placeholder="Search people…"
					aria-label="Search people"
					prefix={<SearchOutlined />}
					suffix={null}
				/>
			</header>
			<PvTable
				columns={columns}
				data={people}
				rowKey="contact_id"
				loading={isLoading}
				emptyText={
					q ? "Nobody matches." : "Nobody yet: people appear as they write."
				}
				onRowClick={(p) => setOpen(p.contact_id)}
				pagination={{ pageSize: 50, hideOnSinglePage: true }}
			/>
			<ContactDrawer id={open} onClose={() => setOpen(null)} onOpen={setOpen} />
		</section>
	);
}
