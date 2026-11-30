import {
	DeleteOutlined,
	EditOutlined,
	ExportOutlined,
	PlusOutlined,
} from "@ant-design/icons";
import { useState } from "react";
import {
	PvButton,
	PvIconButton,
	PvInput,
	PvModal,
	PvPopconfirm,
	PvSpin,
	PvTag,
	pvConfirm,
	pvMessage,
} from "@/ui";
import {
	useDeletePigeonFact,
	useGrantPigeonAccess,
	usePigeonAccess,
	usePigeonContactAccess,
	usePigeonConversationAccess,
	usePigeonGroupSuggestion,
	useRevokePigeonAccess,
	useSavePigeonAccessGroup,
} from "../../../queries";
import { timeAgo } from "../../../utils/dateTime";
import GrantModal from "./AccessGrant";
import { holderInput, holdLabel, untilText } from "./access";
import { errorText, percent } from "./inboxText";

// The pieces of the access screens (as the phone's AccessRows, Memberships,
// Facts and AccessFor): what a holder holds, the groups they sit in, what
// Pigeon knows about you, and one person's or chat's access.

const fail = (e) => pvMessage.error(errorText(e));

// Permissions as rows: what (for a note or a folder, which), how (Ask or
// Auto), and where each comes from (a person's own, the chat's, a group's) or
// until when. The pen changes one (or takes it away); one that comes from a
// group opens the group.
//
// rows: grants (a holder's own: each carries its `holder`) or effective
// permissions (`from`: "direct" is `own`'s, "chat" is `chat`'s, "group" goes
// to `onGroup(group_id)`). own, chat: { kind, id, name }.
export function AccessRows({ rows, own, chat, onGroup, empty }) {
	const [edit, setEdit] = useState(null);
	const list = rows ?? [];
	const holderOf = (row) => {
		if (row.holder) return row.holder;
		if (row.from === "direct") return own;
		if (row.from === "chat") return chat;
		return null;
	};
	if (!list.length)
		return empty ? <p className="inbox-muted">{empty}</p> : null;
	return (
		<ul className="access-rows">
			{list.map((row) => {
				const where = [row.origin, untilText(row.until)]
					.filter(Boolean)
					.join(" · ");
				const holder = holderOf(row);
				const toGroup = row.from === "group" && !!onGroup && !!row.group_id;
				return (
					<li
						key={row.id ?? `${row.grant_id}-${row.tool}`}
						className="access-row"
					>
						<span className="access-row-main">
							<span className="access-row-what">
								<strong>{holdLabel(row)}</strong>
								<PvTag
									color={
										row.mode === "auto"
											? "var(--vp-accent)"
											: "var(--vp-warning)"
									}
								>
									{row.mode === "auto" ? "Auto" : "Ask"}
								</PvTag>
								{row.known === false ? (
									<PvTag color="var(--vp-danger)">Gone</PvTag>
								) : null}
								{row.live === false ? <PvTag>Not yet</PvTag> : null}
								{row.target?.trashed ? (
									<PvTag color="var(--vp-danger)">In the trash</PvTag>
								) : null}
							</span>
							{where ? <span className="inbox-muted">{where}</span> : null}
							{row.example && !row.holder ? (
								<span className="access-faint">{row.example}</span>
							) : null}
						</span>
						{toGroup ? (
							<PvIconButton
								size="sm"
								variant="ghost"
								icon={<ExportOutlined />}
								label={`Open ${row.group ?? "the group"}`}
								onClick={() => onGroup(row.group_id)}
							/>
						) : row.from !== "group" && holder ? (
							<PvIconButton
								size="sm"
								variant="ghost"
								icon={<EditOutlined />}
								label={`Change ${holdLabel(row)}`}
								onClick={() =>
									setEdit({
										holder,
										grant: { ...row, id: row.id ?? row.grant_id },
									})
								}
							/>
						) : null}
					</li>
				);
			})}
			{edit ? (
				<GrantModal
					holder={edit.holder}
					grant={edit.grant}
					onClose={() => setEdit(null)}
				/>
			) : null}
		</ul>
	);
}

// "Add": giving a holder something more.
export function AddGrant({ holder, label = "Add" }) {
	const [open, setOpen] = useState(false);
	return (
		<>
			<PvButton size="sm" icon={<PlusOutlined />} onClick={() => setOpen(true)}>
				{label}
			</PvButton>
			{open ? (
				<GrantModal holder={holder} onClose={() => setOpen(false)} />
			) : null}
		</>
	);
}

// A group for a holder: one of the others, the one Jev would say marked (a
// person's, from how they write), or a new one.
function PickGroup({ holder, taken, onClose }) {
	const access = usePigeonAccess();
	const give = useGrantPigeonAccess();
	const create = useSavePigeonAccessGroup();
	const [name, setName] = useState("");
	const hint = usePigeonGroupSuggestion(
		holder.kind === "contact" ? holder.id : null,
	);
	const others = (access.data?.groups ?? []).filter(
		(g) =>
			!taken.some((m) => m.id === g.id) &&
			!(holder.kind === "group" && g.id === holder.id),
	);
	const suggested = hint.data
		? others.find((g) => g.id === hint.data.group_id)
		: null;
	const join = (group) =>
		give.mutate(
			{ ...holderInput(holder), member_of: group.id },
			{
				onSuccess: () => {
					pvMessage.success(`${holder.name} is in ${group.name}`);
					onClose();
				},
				onError: fail,
			},
		);
	const joinNew = () =>
		create.mutate(
			{ name: name.trim() },
			{ onSuccess: (d) => d?.group && join(d.group), onError: fail },
		);
	return (
		<PvModal
			open
			title={`A group for ${holder.name}`}
			onCancel={onClose}
			footer={null}
			width="440px"
		>
			<div className="access-picker">
				{hint.isLoading && holder.kind === "contact" ? (
					<PvSpin label="Jev is reading how they write…" />
				) : suggested ? (
					<p className="inbox-muted">
						{`Jev would say ${suggested.name}, from how they write (${percent(hint.data.p)} sure).`}
					</p>
				) : null}
				<div className="access-picker-list">
					{others.map((g) => (
						<PvButton
							key={g.id}
							block
							plain
							variant={g.id === suggested?.id ? "primary" : "default"}
							className="access-picker-row"
							disabled={give.isPending}
							onClick={() => join(g)}
						>
							{g.name}
							{g.description ? (
								<span className="inbox-muted"> {g.description}</span>
							) : null}
						</PvButton>
					))}
				</div>
				{others.length ? null : (
					<p className="inbox-muted">No other group: make one.</p>
				)}
				<div className="inbox-contact-facts-head">A new group</div>
				<div className="access-inline">
					<PvInput
						value={name}
						onChange={(e) => setName(e.target.value)}
						placeholder="Friends, Family, Work…"
						maxLength={60}
						aria-label="The new group's name"
					/>
					<PvButton
						variant="primary"
						icon={<PlusOutlined />}
						loading={create.isPending || give.isPending}
						disabled={!name.trim()}
						onClick={joinNew}
					>
						Create and add
					</PvButton>
				</div>
			</div>
		</PvModal>
	);
}

// The groups a person (or a group) sits in: they hold what the group holds.
// A click opens one, ✕ takes them out; "Add to a group" picks another, or
// makes a new one. For a person, Jev says which group they sound like.
//
// holder: { kind: "contact" | "group", id, name } · groups: [{ grant_id, id,
// name, until }] · onOpen(id): to the group.
export function Memberships({ holder, groups, onOpen }) {
	const revoke = useRevokePigeonAccess();
	const [picking, setPicking] = useState(false);
	const list = groups ?? [];
	const takeOut = async (m) => {
		const sure = await pvConfirm({
			title: `Take ${holder.name} out of ${m.name}?`,
			content: `They no longer hold what ${m.name} holds (what they hold on their own stays).`,
			okText: "Take out",
			danger: true,
		});
		if (sure)
			revoke.mutate(m.grant_id, {
				onSuccess: () => pvMessage.success(`Out of ${m.name}`),
				onError: fail,
			});
	};
	return (
		<div className="access-tags">
			{list.map((m) => (
				<PvTag
					key={m.grant_id}
					color="var(--vp-accent)"
					onClick={onOpen ? () => onOpen(m.id) : undefined}
					onRemove={() => takeOut(m)}
				>
					{m.name}
					{m.until ? ` · ${untilText(m.until)}` : ""}
				</PvTag>
			))}
			<PvButton
				size="sm"
				icon={<PlusOutlined />}
				onClick={() => setPicking(true)}
			>
				{list.length ? "Another group" : "Add to a group"}
			</PvButton>
			{picking ? (
				<PickGroup
					holder={holder}
					taken={list}
					onClose={() => setPicking(false)}
				/>
			) : null}
		</div>
	);
}

// What Pigeon knows about you now (your place…): its words, how old, where it
// came from and until when. The bin forgets one.
const SOURCES = { phone: "the phone" };
export function Facts({ facts, empty }) {
	const forget = useDeletePigeonFact();
	const list = facts ?? [];
	if (!list.length) return <p className="inbox-muted">{empty}</p>;
	return (
		<ul className="access-rows">
			{list.map((f) => (
				<li key={f.id} className="access-row">
					<span className="access-row-main">
						<span className="access-row-what">
							<span className="inbox-contact-facts-head">
								{f.label || f.key}
							</span>
							{f.stale ? <PvTag color="var(--vp-warning)">Old</PvTag> : null}
						</span>
						<span>{f.text}</span>
						<span className="access-faint">
							{[
								timeAgo(f.at),
								SOURCES[f.source] ?? null,
								untilText(f.expires_at),
							]
								.filter(Boolean)
								.join(" · ")}
						</span>
					</span>
					<PvPopconfirm
						title="Forget it?"
						description="Pigeon no longer knows it, nor tells it to anyone."
						okText="Forget"
						onConfirm={() =>
							forget.mutate(f.id, {
								onSuccess: () => pvMessage.success("Forgotten"),
								onError: fail,
							})
						}
					>
						<PvIconButton
							size="sm"
							variant="ghost-danger"
							icon={<DeleteOutlined />}
							label="Forget it"
							disabled={forget.isPending}
						/>
					</PvPopconfirm>
				</li>
			))}
		</ul>
	);
}

// The holder's own grants that something else outranks (a group gives more):
// not among what counts, still theirs to change.
const outranked = (own, effective) =>
	(own ?? []).filter(
		(g) => !(effective ?? []).some((e) => e.grant_id === g.id),
	);

// One person's access: what counts for them (their own, their groups') with
// where each comes from, "Add" to give more, and their groups (with Jev's
// suggestion). holder: { kind: "contact", id, name }.
function PersonAccess({ holder, onGroup }) {
	const { data, isLoading, error } = usePigeonContactAccess(holder.id);
	if (isLoading) return <PvSpin block />;
	if (!data) return <p className="inbox-muted">{errorText(error)}</p>;
	const under = outranked(data.own, data.effective);
	return (
		<>
			<div className="access-inline">
				<p className="inbox-muted access-grow">
					What Pigeon may tell them when they ask: on their own, or through a
					group. Anything else it asks you about.
				</p>
				<AddGrant holder={holder} />
			</div>
			<AccessRows
				rows={data.effective}
				own={holder}
				onGroup={onGroup}
				empty="Nothing yet: Pigeon asks you each time."
			/>
			{under.length ? (
				<>
					<div className="inbox-contact-facts-head">
						Their own, where a group gives more
					</div>
					<AccessRows rows={under} />
				</>
			) : null}
			<div className="inbox-contact-facts-head">Their groups</div>
			<Memberships holder={holder} groups={data.groups} onOpen={onGroup} />
		</>
	);
}

// One chat's (a group chat's): only what the chat itself holds counts there.
// holder: { kind: "conversation", id, name }.
function ChatAccess({ holder, onGroup }) {
	const { data, isLoading, error } = usePigeonConversationAccess(holder.id);
	if (isLoading) return <PvSpin block />;
	if (!data) return <p className="inbox-muted">{errorText(error)}</p>;
	const under = outranked(data.own, data.effective);
	return (
		<>
			<div className="access-inline">
				<p className="inbox-muted access-grow">
					In a group chat only what the chat itself holds counts: what one of
					them may hear isn't said in front of the others.
				</p>
				<AddGrant holder={holder} />
			</div>
			<AccessRows
				rows={data.effective}
				chat={holder}
				onGroup={onGroup}
				empty="Nothing yet: Pigeon asks you each time."
			/>
			{under.length ? (
				<>
					<div className="inbox-contact-facts-head">
						This chat's own, where something gives more
					</div>
					<AccessRows rows={under} />
				</>
			) : null}
		</>
	);
}

// A person's or a chat's access, in a dialog. holder: { kind, id, name }.
export function HolderModal({ holder, onClose, onGroup }) {
	return (
		<PvModal
			open
			title={
				holder.kind === "conversation"
					? `${holder.name} (this chat only)`
					: holder.name
			}
			onCancel={onClose}
			footer={null}
			width="560px"
		>
			<div className="access-holder">
				{holder.kind === "conversation" ? (
					<ChatAccess holder={holder} onGroup={onGroup} />
				) : (
					<PersonAccess holder={holder} onGroup={onGroup} />
				)}
			</div>
		</PvModal>
	);
}
