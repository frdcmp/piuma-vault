import {
	ArrowLeftOutlined,
	DeleteOutlined,
	ExperimentOutlined,
	SearchOutlined,
	UserAddOutlined,
} from "@ant-design/icons";
import { useEffect, useState } from "react";
import {
	PvAvatar,
	PvButton,
	PvField,
	PvIconButton,
	PvInput,
	PvModal,
	PvPanel,
	PvPopconfirm,
	PvSegmented,
	PvSpin,
	PvTag,
	PvTextarea,
	pvConfirm,
	pvMessage,
} from "@/ui";
import {
	useDeletePigeonAccessGroup,
	useGrantPigeonAccess,
	usePigeonAccessGroup,
	usePigeonContacts,
	useRevokePigeonAccess,
	useSavePigeonAccessGroup,
	useTryPigeonAccess,
} from "../../../queries";
import { formatDate, formatTime } from "../../../utils/dateTime";
import { AccessRows, AddGrant, Memberships } from "./AccessParts";
import { holdLabel, untilText } from "./access";
import { errorText, initials, percent } from "./inboxText";

// One group (as the phone's Group screen): its name and what it's for, what
// it holds (and takes from the groups it sits in), who's in it, a try of it on
// past messages, and its end.

const fail = (e) => pvMessage.error(errorText(e));

// People for the group, found by name: a click adds one (those in it are marked).
function AddPeople({ group, people, onClose }) {
	const [raw, setRaw] = useState("");
	const [q, setQ] = useState("");
	useEffect(() => {
		const t = setTimeout(() => setQ(raw.trim()), 250);
		return () => clearTimeout(t);
	}, [raw]);
	const { data: found = [], isLoading } = usePigeonContacts(q);
	const add = useGrantPigeonAccess();
	const inIt = new Set(people.map((p) => p.contact_id));
	return (
		<PvModal
			open
			title={`Add to ${group.name}`}
			onCancel={onClose}
			footer={null}
			width="440px"
		>
			<div className="access-picker">
				<PvInput
					value={raw}
					onChange={(e) => setRaw(e.target.value)}
					placeholder="Name, @someone, a number…"
					aria-label="Find someone"
					prefix={<SearchOutlined />}
					suffix={null}
				/>
				{isLoading ? <PvSpin block /> : null}
				<div className="access-picker-list">
					{found.slice(0, 30).map((p) => {
						const there = inIt.has(p.contact_id);
						const adding =
							add.isPending && add.variables?.contact_id === p.contact_id;
						return (
							<PvButton
								key={p.contact_id}
								block
								plain
								variant="text"
								className="access-picker-row"
								disabled={there || add.isPending}
								loading={adding}
								onClick={() =>
									add.mutate(
										{ contact_id: p.contact_id, member_of: group.id },
										{ onError: fail },
									)
								}
							>
								{p.name || (p.slug ? `@${p.slug}` : "Someone")}
								{there ? <span className="inbox-muted"> · in it</span> : null}
							</PvButton>
						);
					})}
				</div>
				{!isLoading && !found.length ? (
					<p className="inbox-muted">Nobody matches.</p>
				) : null}
			</div>
		</PvModal>
	);
}

const WOULD = {
	answer: { label: "Answers", color: "var(--vp-accent)" },
	"ask you": { label: "Asks you", color: "var(--vp-warning)" },
	nothing: { label: "Nothing", color: undefined },
};

// What one of the group's permissions would have done with its people's past
// messages: Jev reads them and says, for each, whether Pigeon would have
// answered, asked you, or seen nothing to answer. One on a note or a folder
// isn't tried: the vault doesn't.
function TryIt({ id, effective }) {
	const attempt = useTryPigeonAccess();
	const options = effective
		.filter((e) => !e.target)
		.map((e) => ({
			value: e.permission,
			label: `${holdLabel(e)} · ${e.mode === "auto" ? "Auto" : "Ask"}`,
		}));
	const [picked, setPicked] = useState(null);
	const permission = options.some((o) => o.value === picked)
		? picked
		: options[0]?.value;
	const r = attempt.data;
	if (!options.length)
		return (
			<p className="inbox-muted">
				{effective.length
					? "What is on a note or a folder can't be tried on past messages."
					: "Give the group a permission first."}
			</p>
		);
	return (
		<>
			<p className="inbox-muted">
				Jev reads what its people wrote lately and says what Pigeon would have
				done with each message. Nothing is sent. It takes a moment.
			</p>
			{options.length > 1 ? (
				<PvSegmented
					size="sm"
					options={options}
					value={permission}
					onChange={setPicked}
				/>
			) : null}
			<div>
				<PvButton
					size="sm"
					icon={<ExperimentOutlined />}
					loading={attempt.isPending}
					onClick={() =>
						attempt.mutate({ group_id: id, permission }, { onError: fail })
					}
				>
					Try it
				</PvButton>
			</div>
			{r ? (
				<>
					<p>
						{`${r.checked ?? 0} messages read: ${r.answered ?? 0} it would have answered, ${r.asked ?? 0} it would have asked you about.`}
					</p>
					<ul className="access-rows">
						{(r.messages ?? []).map((m, i) => {
							const would = WOULD[m.would] ?? WOULD.nothing;
							return (
								// biome-ignore lint/suspicious/noArrayIndexKey: a result's lines, never reordered
								<li key={i} className="access-row">
									<span className="access-row-main">
										<span className="access-row-what">
											<span className="inbox-muted access-grow">
												{[
													m.who,
													m.at
														? `${formatDate(m.at)} ${formatTime(m.at)}`
														: null,
												]
													.filter(Boolean)
													.join(" · ")}
											</span>
											<PvTag color={would.color}>
												{`${would.label} ${percent(m.p)}`.trim()}
											</PvTag>
										</span>
										<span className="access-clip">{m.text}</span>
									</span>
								</li>
							);
						})}
					</ul>
				</>
			) : null}
		</>
	);
}

// The group's page. onOpen(id): another group · onBack: to the access page ·
// onPerson(holder): a person's access.
export default function AccessGroup({ id, onOpen, onBack, onPerson }) {
	const { data, isLoading, error } = usePigeonAccessGroup(id);
	const save = useSavePigeonAccessGroup();
	const remove = useDeletePigeonAccessGroup();
	const out = useRevokePigeonAccess();
	const [form, setForm] = useState({ name: "", description: "" });
	const [adding, setAdding] = useState(false);
	const group = data?.group;
	useEffect(() => {
		if (group)
			setForm({ name: group.name ?? "", description: group.description ?? "" });
	}, [group]);

	const dirty =
		group &&
		(form.name.trim() !== (group.name ?? "") ||
			form.description.trim() !== (group.description ?? ""));
	const onSave = () =>
		save.mutate(
			{ id, name: form.name.trim(), description: form.description.trim() },
			{ onSuccess: () => pvMessage.success("Saved"), onError: fail },
		);
	const onDelete = async () => {
		const sure = await pvConfirm({
			title: `Delete ${group?.name ?? "the group"}?`,
			content:
				"Its people keep what they hold on their own and from other groups; what they held through this one goes.",
			okText: "Delete",
			cancelText: "Keep it",
			danger: true,
		});
		if (sure)
			remove.mutate(id, {
				onSuccess: () => {
					pvMessage.success("Deleted");
					onBack();
				},
				onError: fail,
			});
	};
	const holder = { kind: "group", id, name: group?.name ?? "the group" };
	const people = data?.people ?? [];
	// what comes from the groups it sits in: changed there, not here
	const inherited = (data?.effective ?? []).filter((e) => e.from === "group");

	return (
		<section className="inbox-pane">
			<header className="inbox-pane-head">
				<PvIconButton
					icon={<ArrowLeftOutlined />}
					label="Back to access"
					onClick={onBack}
				/>
				<h1>{group?.name ?? "Group"}</h1>
				{group ? (
					<PvButton
						size="sm"
						variant="danger"
						icon={<DeleteOutlined />}
						loading={remove.isPending}
						onClick={onDelete}
					>
						Delete
					</PvButton>
				) : null}
			</header>
			{isLoading ? (
				<PvSpin block label="loading…" />
			) : !group ? (
				<p className="inbox-muted">
					{error ? errorText(error) : "This group is gone."}
				</p>
			) : (
				<>
					<PvPanel title="The group">
						<PvField label="Name">
							<PvInput
								value={form.name}
								onChange={(e) =>
									setForm((f) => ({ ...f, name: e.target.value }))
								}
								placeholder="Its name"
								maxLength={60}
							/>
						</PvField>
						<PvField
							label="Who it's for"
							hint="Jev reads this to say which group someone new sounds like."
						>
							<PvTextarea
								value={form.description}
								onChange={(e) =>
									setForm((f) => ({ ...f, description: e.target.value }))
								}
								autoSize
								placeholder="The people I'd tell where I am"
								maxLength={300}
							/>
						</PvField>
						{dirty ? (
							<div className="access-actions">
								<PvButton
									size="sm"
									variant="primary"
									loading={save.isPending}
									disabled={!form.name.trim()}
									onClick={onSave}
								>
									Save
								</PvButton>
							</div>
						) : null}
					</PvPanel>

					<PvPanel title="What it holds" extra={<AddGrant holder={holder} />}>
						<AccessRows
							rows={data.permissions}
							empty="Nothing of its own yet."
						/>
						{inherited.length ? (
							<>
								<div className="inbox-contact-facts-head">
									From the groups it sits in
								</div>
								<AccessRows rows={inherited} onGroup={onOpen} />
							</>
						) : null}
					</PvPanel>

					<PvPanel title="Sits in">
						<p className="inbox-muted">
							A group in another holds what that one holds too.
						</p>
						<Memberships
							holder={holder}
							groups={data.sits_in}
							onOpen={onOpen}
						/>
						{(data.groups ?? []).length ? (
							<>
								<div className="inbox-contact-facts-head">Groups in it</div>
								<div className="access-tags">
									{data.groups.map((g) => (
										<PvTag
											key={g.grant_id ?? g.id}
											color="var(--vp-accent)"
											onClick={() => onOpen(g.id)}
										>
											{g.name}
										</PvTag>
									))}
								</div>
							</>
						) : null}
					</PvPanel>

					<PvPanel
						title={`People (${people.length})`}
						extra={
							<PvButton
								size="sm"
								icon={<UserAddOutlined />}
								onClick={() => setAdding(true)}
							>
								Add people
							</PvButton>
						}
					>
						{people.length ? (
							<ul className="access-rows">
								{people.map((p) => (
									<li key={p.grant_id} className="access-row">
										<PvAvatar size={28} src={p.avatar ?? undefined}>
											{initials(p.name || p.slug)}
										</PvAvatar>
										<span className="access-row-main">
											<PvButton
												size="sm"
												variant="text"
												plain
												className="access-link"
												onClick={() =>
													onPerson({
														kind: "contact",
														id: p.contact_id,
														name: p.name || p.slug || "Someone",
													})
												}
											>
												{p.name || p.slug || "Someone"}
											</PvButton>
											{p.until ? (
												<span className="access-faint">
													{untilText(p.until)}
												</span>
											) : null}
										</span>
										<PvPopconfirm
											title={`Take ${p.name || "them"} out?`}
											description={`They no longer hold what ${group.name} holds.`}
											okText="Take out"
											onConfirm={() =>
												out.mutate(p.grant_id, { onError: fail })
											}
										>
											<PvIconButton
												size="sm"
												variant="ghost-danger"
												icon="×"
												label={`Take ${p.name || "them"} out`}
												disabled={out.isPending}
											/>
										</PvPopconfirm>
									</li>
								))}
							</ul>
						) : (
							<p className="inbox-muted">Nobody yet.</p>
						)}
					</PvPanel>

					<PvPanel title="Try it">
						<div className="access-try">
							<TryIt id={id} effective={data.effective ?? []} />
						</div>
					</PvPanel>
				</>
			)}
			{adding && group ? (
				<AddPeople
					group={group}
					people={people}
					onClose={() => setAdding(false)}
				/>
			) : null}
		</section>
	);
}
