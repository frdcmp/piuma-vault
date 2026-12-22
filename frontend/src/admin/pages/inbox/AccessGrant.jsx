import {
	CheckOutlined,
	FileOutlined,
	FolderOutlined,
	SearchOutlined,
} from "@ant-design/icons";
import { useEffect, useState } from "react";
import {
	PvButton,
	PvField,
	PvInput,
	PvModal,
	PvPopconfirm,
	PvSegmented,
	PvSelect,
	PvSpin,
	pvConfirm,
	pvMessage,
} from "@/ui";
import {
	useFolders,
	useGrantPigeonAccess,
	useNotes,
	usePigeonAccess,
	usePigeonAccessGroup,
	usePigeonContactAccess,
	usePigeonConversationAccess,
	useRevokePigeonAccess,
} from "../../../queries";
import {
	ENDS,
	endOf,
	foldersToGive,
	holderInput,
	holdLabel,
	isPrivate,
	MODE_LABEL,
	permissionOf,
	reaches,
	sameTarget,
	targetInput,
	targetLabel,
	untilText,
} from "./access";
import { errorText } from "./inboxText";

// Giving someone permissions: what (the tools of the vault's catalogue), how
// much of it (its levels, each with what an answer sounds like), whether
// Pigeon asks first or answers on its own, and until when. What is picked on
// a tool is kept while the others are looked at, and one button saves all of
// it; a tool nothing was picked on is left as it is. A tool that `targets`
// gives one thing of yours at a time: its permission is on a note or a
// folder, picked here, and a holder may have several. As the phone's.

const MODES = [
	{ value: "ask", label: "Ask me" },
	{ value: "auto", label: "Auto" },
];
const MODE_TEXT = {
	ask: "Pigeon writes the reply and leaves it as a card: nothing goes out until you send it.",
	auto: "Pigeon answers by itself and tells you in the chat.",
};

const fail = (e) => pvMessage.error(errorText(e));

// Picking what a permission is on: one of the vault's notes, found by
// searching, or a folder (every note in and under it, the ones added later
// too). Nothing of /contacts is offered, nor the top of the vault.
// onPick(target): { kind: "note", note_id, title, folder } or { kind:
// "folder", folder }.
function TargetPicker({ onClose, onPick }) {
	const [raw, setRaw] = useState("");
	const [q, setQ] = useState("");
	useEffect(() => {
		const t = setTimeout(() => setQ(raw.trim()), 250);
		return () => clearTimeout(t);
	}, [raw]);
	const all = useFolders();
	const found = useNotes({ search: q, limit: 50 }, { enabled: !!q });
	const word = q.toLowerCase();
	const folders = foldersToGive(Array.isArray(all.data) ? all.data : []).filter(
		(f) => f.toLowerCase().includes(word),
	);
	const notes = (q ? (found.data?.data ?? []) : []).filter(
		(n) => !isPrivate(n.folder),
	);
	const busy = raw.trim() !== q || all.isLoading || found.isFetching;
	const pick = (target) => {
		onPick(target);
		onClose();
	};
	return (
		<PvModal
			open
			title="Which note or folder"
			onCancel={onClose}
			footer={null}
			width="480px"
		>
			<div className="access-picker">
				<PvInput
					value={raw}
					onChange={(e) => setRaw(e.target.value)}
					placeholder="A note's title, or what is in it…"
					aria-label="Search notes and folders"
					prefix={<SearchOutlined />}
					suffix={busy ? <PvSpin /> : null}
				/>
				<p className="inbox-muted">
					One note, or a folder: every note in and under it, the ones added
					later too.
				</p>
				{all.error || found.error ? (
					<p className="access-bad">{errorText(all.error ?? found.error)}</p>
				) : null}
				<div className="access-picker-list">
					{folders.map((f) => (
						<PvButton
							key={f}
							block
							plain
							variant="text"
							icon={<FolderOutlined />}
							className="access-picker-row"
							onClick={() => pick({ kind: "folder", folder: f })}
						>
							{f}
						</PvButton>
					))}
					{notes.map((n) => (
						<PvButton
							key={n.id}
							block
							plain
							variant="text"
							icon={<FileOutlined />}
							className="access-picker-row"
							onClick={() =>
								pick({
									kind: "note",
									note_id: n.id,
									title: n.title,
									folder: n.folder ?? "/",
								})
							}
						>
							{n.title || "Untitled"}
							<span className="inbox-muted"> {n.folder}</span>
						</PvButton>
					))}
				</div>
				{q && !busy && !folders.length && !notes.length ? (
					<p className="inbox-muted">Nothing matches.</p>
				) : null}
				{!q && all.data && !folders.length ? (
					<p className="inbox-muted">
						No folder to give yet: search for a note.
					</p>
				) : null}
			</div>
		</PvModal>
	);
}

// What a holder holds now ({ own, effective }), read when the dialog opens
// without a grant of theirs: the tool picked starts from their own grant of
// it, and what counts for them from elsewhere is said.
function useHeld(holder, on) {
	const id = (kind) => (on && holder?.kind === kind ? holder.id : null);
	const contact = usePigeonContactAccess(id("contact"));
	const chat = usePigeonConversationAccess(
		id("conversation"),
		!!id("conversation"),
	);
	const group = usePigeonAccessGroup(id("group"));
	const d =
		(id("contact") && contact.data) ||
		(id("conversation") && chat.data) ||
		(id("group") && group.data) ||
		null;
	return {
		own: d?.own ?? d?.permissions ?? [],
		effective: d?.effective ?? [],
	};
}

// "City · Auto, from Friends", "/shared · Ask me, from Friends"
const countsText = (e) =>
	[
		e.target ? targetLabel(e.target) : null,
		e.has_levels ? e.level_label : null,
		MODE_LABEL[e.mode],
	]
		.filter(Boolean)
		.join(" · ") + (e.origin ? `, ${e.origin}` : "");

// What a target is, under its name.
const targetText = (t) => {
	if (t.kind === "folder")
		return "Every note in and under it, the ones added later too.";
	if (t.trashed) return "In the trash: nothing is told from it.";
	return t.folder ? `One note, in ${t.folder}` : "One note";
};

// One tool as the dialog shows it and would save it: what the holder has of
// it (`current`: their own, one per tool, or per note or folder; `elsewhere`:
// what counts for them from a group or the chat) with what was picked here
// (`draft`: { level, mode, long, target, remove }, only what was touched) over
// it. about: { grant, given, held }.
function plan(tool, draft, { grant, given, held }) {
	const target = tool.targets
		? (grant?.target ?? draft?.target ?? given ?? null)
		: null;
	const current =
		grant ??
		held.own.find(
			(g) =>
				g.tool === tool.tool &&
				(!tool.targets || (target && sameTarget(g.target, target))),
		) ??
		null;
	// for a note or folder, what reaches it (a folder above it, held anywhere)
	const elsewhere = grant
		? []
		: held.effective.filter(
				(e) =>
					e.tool === tool.tool &&
					e.grant_id !== current?.id &&
					(!tool.targets || (target && reaches(e.target, target))),
			);
	const levels = tool.levels ?? [];
	// a grant for every level ("*") reaches the last one
	const levelOf = (name) =>
		levels.find((l) => l.name === name) ??
		(name === "*" ? levels.at(-1) : levels[0]);
	// it starts from what they have: their own, else what counts for them from
	// elsewhere (the most of it: saving less than that changes nothing)
	const from = current ?? elsewhere[0] ?? {};
	const at = levelOf(draft?.level ?? from.level);
	const how = tool.ask_only ? "ask" : (draft?.mode ?? from.mode ?? "ask");
	// a grant that ends keeps its end unless another is picked
	const kept = current?.until ? "keep" : "none";
	const long = draft?.long === "keep" ? kept : (draft?.long ?? kept);
	const remove = !!draft?.remove && !!current;
	return {
		tool,
		target,
		current,
		elsewhere,
		at,
		how,
		long,
		remove,
		what: target ? `${tool.label} · ${targetLabel(target)}` : tool.label,
		// something to save: given newly, taken away, or not as they hold it
		changed:
			!!draft &&
			(!current ||
				remove ||
				at?.name !== levelOf(current.level)?.name ||
				how !== (tool.ask_only ? "ask" : current.mode) ||
				long !== kept),
		// one that `targets` waits for its note or folder
		ready: remove || !tool.targets || !!target,
		// what is picked shows: theirs, or picked here
		lit: (!!draft || !!current) && !remove,
	};
}

// "Place: City · Ask me, until 18:00", "Calendar: taken away"
const planText = (p) => {
	if (p.remove) return `${p.what}: taken away`;
	if (!p.ready) return `${p.what}: pick a note or a folder`;
	const until = untilText(p.long === "keep" ? p.current.until : endOf(p.long));
	const how = [p.tool.has_levels ? p.at?.label : null, MODE_LABEL[p.how]]
		.filter(Boolean)
		.join(" · ");
	return `${p.what}: ${how}${until ? `, ${until}` : ""}`;
};

// "where you are right now (city)": what Auto tells, in the words that ask
// once more.
const toldText = (p) => {
	const detail = p.target
		? targetLabel(p.target)
		: p.tool.has_levels && p.at
			? p.at.label.toLowerCase()
			: null;
	return `${p.tool.gives}${detail ? ` (${detail})` : ""}`;
};

// holder: { kind: "contact" | "conversation" | "group", id, name } · grant:
// one of the holder's own, to change or take away, alone (without it: every
// tool, each starting from their own of it, if any). Mounted while open.
export default function GrantModal({ onClose, holder, grant }) {
	const access = usePigeonAccess();
	const give = useGrantPigeonAccess();
	const revoke = useRevokePigeonAccess();
	const catalogue = access.data?.catalogue ?? [];
	const only = grant?.tool;
	const [name, setName] = useState(only ?? null);
	// what was picked, by tool: kept from tool to tool until it's saved
	const [drafts, setDrafts] = useState({});
	const [saving, setSaving] = useState(false);
	const [picking, setPicking] = useState(false);
	const held = useHeld(holder, !grant);

	const about = { grant, given: null, held };
	const tool =
		catalogue.find((t) => t.tool === name) ?? (grant ? null : catalogue[0]);
	const draft = tool ? drafts[tool.tool] : null;
	const p = tool ? plan(tool, draft, about) : null;
	const edit = (patch) =>
		setDrafts((d) => ({
			...d,
			[tool.tool]: { ...d[tool.tool], remove: false, ...patch },
		}));
	const undo = (names) =>
		setDrafts((d) =>
			Object.fromEntries(Object.entries(d).filter(([k]) => !names.includes(k))),
		);
	// all of it, every tool's
	const pending = catalogue
		.filter((t) => drafts[t.tool])
		.map((t) => plan(t, drafts[t.tool], about))
		.filter((x) => x.changed);
	const autos = pending.filter(
		(x) => !x.remove && x.how === "auto" && x.current?.mode !== "auto",
	);
	const ends = p?.current?.until
		? [{ value: "keep", label: untilText(p.current.until) }, ...ENDS]
		: ENDS;
	const taking = revoke.isPending && !saving;

	const save = async () => {
		if (autos.length) {
			const told = autos.map(toldText);
			const sure = await pvConfirm({
				title: "Answer by itself?",
				content: `When ${holder?.name ?? "they"} ask${holder?.kind === "group" ? "" : "s"} and Jev is sure that's what they ask, Pigeon tells them ${told.length > 1 ? `${told.slice(0, -1).join(", ")} and ${told.at(-1)}` : told[0]} without asking you, and says so in the chat. Unsure, it asks you.`,
				okText: "Auto",
				cancelText: "Ask me instead",
			});
			if (!sure) {
				setDrafts((d) => ({
					...d,
					...Object.fromEntries(
						autos.map((x) => [x.tool.tool, { ...d[x.tool.tool], mode: "ask" }]),
					),
				}));
				return;
			}
		}
		const saved = [];
		setSaving(true);
		try {
			for (const x of pending) {
				if (x.remove) await revoke.mutateAsync(x.current.id);
				else
					await give.mutateAsync({
						...holderInput(holder),
						...(x.target && targetInput(x.target)),
						permission: permissionOf(x.tool, x.at?.name, x.how),
						until: x.long === "keep" ? x.current.until : endOf(x.long),
					});
				saved.push(x.tool.tool);
			}
		} catch (e) {
			// what went through is theirs now; the rest stays picked
			undo(saved);
			fail(e);
			return;
		} finally {
			setSaving(false);
		}
		const [one] = pending;
		pvMessage.success(
			pending.length > 1
				? "Saved"
				: one.remove
					? "Taken away"
					: one.current
						? "Changed"
						: `${holder.name} may: ${one.what}`,
		);
		onClose();
	};
	const take = () =>
		revoke.mutate(grant.id, {
			onSuccess: () => {
				pvMessage.success("Taken away");
				onClose();
			},
			onError: fail,
		});

	return (
		<PvModal
			open
			title={
				holder?.name ? `Pigeon may tell ${holder.name}` : "Pigeon may tell"
			}
			onCancel={onClose}
			width="560px"
			footer={
				<div className="access-grant-foot">
					{grant ? (
						<PvPopconfirm
							title={`Take ${holdLabel(grant)} away?`}
							description="Pigeon asks you again before telling it."
							okText="Take away"
							onConfirm={take}
						>
							<PvButton variant="danger" loading={taking} disabled={saving}>
								Take away
							</PvButton>
						</PvPopconfirm>
					) : null}
					<span className="access-grow" />
					<PvButton onClick={onClose}>Cancel</PvButton>
					{tool ? (
						<PvButton
							variant="primary"
							icon={<CheckOutlined />}
							loading={saving}
							disabled={
								taking || !pending.length || pending.some((x) => !x.ready)
							}
							onClick={save}
						>
							{pending.length > 1
								? `Save ${pending.length} changes`
								: pending[0] && !pending[0].current
									? "Allow"
									: "Save"}
						</PvButton>
					) : null}
				</div>
			}
		>
			<div className="access-grant">
				{access.isLoading ? <PvSpin block /> : null}
				{!access.isLoading && !catalogue.length ? (
					<p className="inbox-muted">The vault has nothing to give yet.</p>
				) : null}
				{grant && !tool && catalogue.length ? (
					// a grant the catalogue doesn't list on its own ("Everything", or a
					// tool that's gone): it can only be taken away
					<p className="inbox-muted">
						{`${holdLabel(grant)}: this one was given elsewhere and can only be taken away here.`}
					</p>
				) : null}
				{tool ? (
					<>
						{grant ? (
							<strong>{tool.label}</strong>
						) : (
							<div className="access-tools">
								{catalogue.map((t) => (
									<PvButton
										key={t.tool}
										size="sm"
										plain
										variant={t.tool === tool.tool ? "primary" : "default"}
										onClick={() => setName(t.tool)}
									>
										{t.label}
										{pending.some((x) => x.tool === t) ? " •" : ""}
									</PvButton>
								))}
							</div>
						)}
						{tool.targets ? (
							<PvField
								label="Which"
								as="div"
								hint={p.target ? targetText(p.target) : null}
							>
								<PvButton
									plain
									icon={
										p.target?.kind === "note" ? (
											<FileOutlined />
										) : p.target ? (
											<FolderOutlined />
										) : (
											<SearchOutlined />
										)
									}
									disabled={!!grant}
									onClick={() => setPicking(true)}
								>
									{p.target
										? p.target.kind === "note"
											? p.target.title
											: p.target.folder
										: "Pick a note or a folder"}
								</PvButton>
							</PvField>
						) : null}
						{p.current && !grant ? (
							<p className="access-line">
								{`They hold: ${countsText({ ...p.current, has_levels: tool.has_levels, origin: "", target: null })}${p.current.until ? `, ${untilText(p.current.until)}` : ""}.`}
							</p>
						) : null}
						{p.elsewhere.map((e) => (
							<p key={`${e.grant_id}-${e.mode}`} className="access-line">
								{`Counts now: ${countsText(e)}.`}
							</p>
						))}
						<p className="inbox-muted">
							{`Pigeon may tell them ${tool.gives}${p.target ? `: ${targetLabel(p.target)}` : ""}.`}
							{tool.live === false
								? " Pigeon doesn't use this yet: it can be given now, and nothing is told until it does."
								: ""}
						</p>
						{p.remove ? (
							<p className="access-line">Taken away when you save.</p>
						) : p.lit ? null : (
							<p className="inbox-muted">Not given: pick below to give it.</p>
						)}
						{tool.has_levels ? (
							<PvField
								label="How much"
								as="div"
								hint={p.lit ? p.at?.example : null}
							>
								<PvSegmented
									size="sm"
									options={tool.levels.map((l) => ({
										value: l.name,
										label: l.label,
									}))}
									value={p.lit ? p.at?.name : null}
									onChange={(level) => edit({ level })}
								/>
							</PvField>
						) : null}
						<PvField
							label="How"
							as="div"
							hint={
								p.lit || tool.ask_only
									? `${MODE_TEXT[p.how]}${tool.ask_only ? " This one only asks for now." : ""}${
											p.how === "auto" && access.data?.auto_enabled === false
												? " Auto is switched off in the Inbox's settings: until it's on, Pigeon asks."
												: ""
										}`
									: null
							}
						>
							{tool.ask_only ? null : (
								<PvSegmented
									size="sm"
									options={MODES}
									value={p.lit ? p.how : null}
									onChange={(mode) => edit({ mode })}
								/>
							)}
						</PvField>
						<PvField label="Until">
							<PvSelect
								size="sm"
								options={ends}
								value={p.lit ? p.long : null}
								placeholder="Until…"
								onChange={(long) => edit({ long })}
							/>
						</PvField>
						<div className="access-actions">
							{draft ? (
								<PvButton
									size="sm"
									variant="text"
									disabled={saving}
									onClick={() => undo([tool.tool])}
								>
									Undo
								</PvButton>
							) : null}
							{p.current && !p.remove && !grant ? (
								<PvButton
									size="sm"
									variant="text"
									disabled={saving}
									onClick={() => edit({ remove: true })}
								>
									Take away
								</PvButton>
							) : null}
						</div>
						{pending.length && !grant ? (
							<div className="access-pending">
								<div className="inbox-contact-facts-head">To save</div>
								{pending.map((x) => (
									<div key={x.tool.tool}>{planText(x)}</div>
								))}
							</div>
						) : null}
					</>
				) : null}
			</div>
			{picking ? (
				<TargetPicker
					onClose={() => setPicking(false)}
					onPick={(target) => edit({ target })}
				/>
			) : null}
		</PvModal>
	);
}
