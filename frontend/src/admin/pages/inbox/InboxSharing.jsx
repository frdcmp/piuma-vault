import {
	ArrowLeftOutlined,
	ExportOutlined,
	KeyOutlined,
	PauseOutlined,
	PlusOutlined,
} from "@ant-design/icons";
import { useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import {
	PvButton,
	PvField,
	PvIconButton,
	PvInput,
	PvModal,
	PvSegmented,
	PvSelect,
	PvSpin,
	PvSwitch,
	PvTabs,
	PvTag,
	pvMessage,
} from "@/ui";
import {
	usePausePigeonSharing,
	usePigeonAccess,
	usePigeonContacts,
	usePigeonFacts,
	usePigeonUses,
	useResumePigeonSharing,
	useSavePigeonAccessGroup,
} from "../../../queries";
import { timeAgo } from "../../../utils/dateTime";
import AccessGroup from "./AccessGroup";
import { AccessRows, Facts, HolderModal } from "./AccessParts";
import { holdLabel, PAUSES, pauseUntil, untilText } from "./access";
import { errorText } from "./inboxText";

// What Pigeon may tell the people who write (the user's place, their calendar,
// a note of theirs), and to whom: a person, a chat or a group holds a
// permission, and Pigeon asks you first or answers by itself, as the
// permission says (also from a note's or a folder's menu in Notes, the phone's
// app, or by asking Claude). Here: the pause, the groups, who holds what on
// their own, what Pigeon knows about you and what it told lately.

const fail = (e) => pvMessage.error(errorText(e));

// Under the rail's head while telling is paused; Resume brings it back.
export function SharingStrip() {
	const { data } = usePigeonAccess();
	const resume = useResumePigeonSharing();
	const paused = data?.paused;
	if (!paused) return null;
	return (
		<div className="inbox-away" role="status">
			<KeyOutlined />
			<span className="inbox-away-text">
				<Link to="/inbox/access">Telling paused</Link>
				{paused.until ? ` · ${untilText(paused.until)}` : ""}
			</span>
			<PvButton
				size="sm"
				loading={resume.isPending}
				onClick={() => resume.mutate(undefined, { onError: fail })}
			>
				Resume
			</PvButton>
		</div>
	);
}

// The settings' switch.
export function SharingField() {
	const { data } = usePigeonAccess();
	const pause = usePausePigeonSharing();
	const resume = useResumePigeonSharing();
	if (!data) return null;
	const paused = data.paused;
	return (
		<PvField
			label="Telling people"
			as="div"
			hint={
				<>
					Where you are, whether you're free, what is in a note you shared: only
					to who you allowed (<Link to="/inbox/access">Access</Link>). Off:
					Pigeon tells nobody any of it.
				</>
			}
		>
			<PvSwitch
				checked={!paused}
				loading={pause.isPending || resume.isPending}
				onChange={(on) =>
					(on ? resume : pause).mutate(undefined, { onError: fail })
				}
				label={
					paused
						? `Paused${paused.until ? ` ${untilText(paused.until)}` : ""}`
						: "To who you allowed"
				}
			/>
		</PvField>
	);
}

// Pausing: for how long. While it's paused Pigeon tells nobody anything by
// itself; nothing is taken away.
function PauseModal({ onClose }) {
	const pause = usePausePigeonSharing();
	const [long, setLong] = useState("60");
	const go = () =>
		pause.mutate(
			{ until: pauseUntil(long) },
			{
				onSuccess: () => {
					pvMessage.success("Telling is paused");
					onClose();
				},
				onError: fail,
			},
		);
	return (
		<PvModal
			open
			title="Pause telling"
			onCancel={onClose}
			onConfirm={go}
			confirmText="Pause"
			width="440px"
		>
			<div className="access-picker">
				<p className="inbox-muted">
					While it's paused Pigeon tells nobody where you are, whether you're
					free or anything else by itself: it asks you each time, whatever they
					were given. Nothing is taken away, and it all counts again after.
				</p>
				<PvSegmented
					size="sm"
					block
					options={PAUSES}
					value={long}
					onChange={setLong}
				/>
			</div>
		</PvModal>
	);
}

// A new group's name; made, it opens.
function NewGroup({ onClose, onMade }) {
	const create = useSavePigeonAccessGroup();
	const [name, setName] = useState("");
	const go = () =>
		name.trim() &&
		create.mutate(
			{ name: name.trim() },
			{
				onSuccess: (d) => {
					onClose();
					if (d?.group?.id) onMade(d.group.id);
				},
				onError: fail,
			},
		);
	return (
		<PvModal
			open
			title="New group"
			onCancel={onClose}
			onConfirm={go}
			confirmText="Create"
			width="400px"
		>
			<PvInput
				value={name}
				onChange={(e) => setName(e.target.value)}
				placeholder="Friends, Family, Work…"
				maxLength={60}
				aria-label="The group's name"
			/>
		</PvModal>
	);
}

const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;

// The groups: who's in each, what each holds, where each sits.
function Groups({ groups, onOpen }) {
	const [naming, setNaming] = useState(false);
	return (
		<div className="access-tab">
			{groups.length ? (
				<ul className="access-rows">
					{groups.map((g) => (
						<li key={g.id} className="access-row">
							<span className="access-row-main">
								<PvButton
									variant="text"
									plain
									className="access-link"
									onClick={() => onOpen(g.id)}
								>
									<strong>{g.name}</strong>
								</PvButton>
								<span className="inbox-muted">
									{[
										count(g.people ?? 0, "person", "people"),
										(g.permissions ?? []).map(holdLabel).join(", ") ||
											"holds nothing",
										(g.sits_in ?? []).length
											? `in ${g.sits_in.map((m) => m.name).join(", ")}`
											: null,
									]
										.filter(Boolean)
										.join(" · ")}
								</span>
								{g.description ? (
									<span className="access-faint">{g.description}</span>
								) : null}
							</span>
							<PvIconButton
								size="sm"
								variant="ghost"
								icon={<ExportOutlined />}
								label={`Open ${g.name}`}
								onClick={() => onOpen(g.id)}
							/>
						</li>
					))}
				</ul>
			) : (
				<p className="inbox-muted">
					None yet. A group holds permissions for everyone in it: Friends,
					Family, Work.
				</p>
			)}
			<div>
				<PvButton
					size="sm"
					icon={<PlusOutlined />}
					onClick={() => setNaming(true)}
				>
					New group
				</PvButton>
			</div>
			{naming ? (
				<NewGroup onClose={() => setNaming(false)} onMade={onOpen} />
			) : null}
		</div>
	);
}

// Who holds something outside a group: people and chats, each with what
// they hold; another person's access is opened from the picker.
function Direct({ direct, onHolder }) {
	const { data: people = [] } = usePigeonContacts("");
	return (
		<div className="access-tab">
			<PvField
				label="Someone else"
				hint="What Pigeon may tell them, their groups, and what Jev would say."
			>
				<PvSelect
					size="sm"
					value={null}
					placeholder="Pick someone…"
					options={people.map((p) => ({
						value: p.contact_id,
						label: p.name || (p.slug ? `@${p.slug}` : "Someone"),
					}))}
					onChange={(id) => {
						const p = people.find((x) => x.contact_id === id);
						if (p)
							onHolder({
								kind: "contact",
								id,
								name: p.name || (p.slug ? `@${p.slug}` : "Someone"),
							});
					}}
				/>
			</PvField>
			{direct.length ? (
				direct.map((h) => (
					<div key={`${h.kind}${h.id}`} className="access-holder">
						<div className="access-inline">
							<PvButton
								variant="text"
								plain
								className="access-link"
								onClick={() => onHolder(h)}
							>
								<strong>
									{h.kind === "conversation"
										? `${h.name} (this chat only)`
										: h.name}
								</strong>
							</PvButton>
						</div>
						<AccessRows rows={h.grants} />
					</div>
				))
			) : (
				<p className="inbox-muted">Nobody holds anything outside a group.</p>
			)}
		</div>
	);
}

// The replies that used something lately: who, what, how it went; a click
// opens the chat (where "This was wrong" is).
function Uses() {
	const { data: uses = [], isLoading, error } = usePigeonUses({ limit: 50 });
	if (isLoading) return <PvSpin block />;
	if (error) return <p className="inbox-muted">{errorText(error)}</p>;
	if (!uses.length)
		return (
			<p className="inbox-muted">Pigeon hasn't told anyone anything yet.</p>
		);
	return (
		<ul className="access-rows">
			{uses.map((u) => (
				<li key={u.action_id} className="access-row">
					<span className="access-row-main">
						<span className="access-row-what">
							<Link to={`/inbox/${u.conversation_id}`}>
								<strong>{u.who}</strong>
							</Link>
							{(u.used ?? []).some((x) => x.wrong) ? (
								<PvTag color="var(--vp-danger)">Wrong</PvTag>
							) : null}
						</span>
						<span className="inbox-muted">
							{[
								(u.used ?? []).map(holdLabel).join(", "),
								u.status === "pending" ? "waiting for you" : null,
								timeAgo(u.at),
							]
								.filter(Boolean)
								.join(" · ")}
						</span>
						{u.text ? <span className="access-clip">{u.text}</span> : null}
					</span>
				</li>
			))}
		</ul>
	);
}

// The page; `?group=<id>` is one group's.
export default function InboxSharing() {
	const [params, setParams] = useSearchParams();
	const navigate = useNavigate();
	const { data, isLoading, error } = usePigeonAccess();
	const { data: facts = [] } = usePigeonFacts();
	const resume = useResumePigeonSharing();
	const [pausing, setPausing] = useState(false);
	const [holder, setHolder] = useState(null);
	const groupId = params.get("group");
	const tab = params.get("tab") ?? "groups";
	const openGroup = (id) => {
		setHolder(null);
		navigate(`/inbox/access?group=${id}`);
	};

	const holderModal = holder ? (
		<HolderModal
			holder={holder}
			onClose={() => setHolder(null)}
			onGroup={openGroup}
		/>
	) : null;

	if (groupId)
		return (
			<>
				<AccessGroup
					key={groupId}
					id={groupId}
					onOpen={openGroup}
					onBack={() => navigate("/inbox/access")}
					onPerson={setHolder}
				/>
				{holderModal}
			</>
		);

	const paused = data?.paused;
	return (
		<section className="inbox-pane">
			<header className="inbox-pane-head">
				<PvIconButton
					to="/inbox"
					icon={<ArrowLeftOutlined />}
					label="Back to the chats"
					className="inbox-back"
				/>
				<h1>Access</h1>
				{!data ? null : paused ? (
					<PvButton
						size="sm"
						loading={resume.isPending}
						onClick={() =>
							resume.mutate(undefined, {
								onSuccess: () => pvMessage.success("Telling is on again"),
								onError: fail,
							})
						}
					>
						Resume telling
					</PvButton>
				) : (
					<PvButton
						size="sm"
						icon={<PauseOutlined />}
						onClick={() => setPausing(true)}
					>
						Pause telling
					</PvButton>
				)}
			</header>
			<p className="inbox-muted">
				What Pigeon may tell the people who write, and to whom: a person, a chat
				or a group holds a permission, and Pigeon asks you first or answers by
				itself, as the permission says. Anything else it asks you about.
				{paused
					? ` Paused now${paused.until ? `, ${untilText(paused.until)}` : ""}: Pigeon tells nobody anything by itself.`
					: ""}
			</p>
			{isLoading ? (
				<PvSpin block label="loading…" />
			) : !data ? (
				<p className="inbox-muted">
					{error ? errorText(error) : "This vault doesn't have it yet."}
				</p>
			) : (
				<PvTabs
					activeKey={tab}
					onChange={(k) => setParams({ tab: k }, { replace: true })}
					items={[
						{
							key: "groups",
							label: `Groups (${(data.groups ?? []).length})`,
							children: (
								<Groups groups={data.groups ?? []} onOpen={openGroup} />
							),
						},
						{
							key: "people",
							label: "People and chats",
							children: (
								<Direct direct={data.direct ?? []} onHolder={setHolder} />
							),
						},
						{
							key: "facts",
							label: "What Pigeon knows",
							children: (
								<div className="access-tab">
									<p className="inbox-muted">
										What Pigeon knows about you now, to tell who may hear it
										(your place comes from the phone's app).
									</p>
									<Facts
										facts={facts}
										empty="Nothing: no place, nothing else."
									/>
								</div>
							),
						},
						{
							key: "used",
							label: "Told lately",
							children: (
								<div className="access-tab">
									<Uses />
								</div>
							),
						},
					]}
				/>
			)}
			{pausing ? <PauseModal onClose={() => setPausing(false)} /> : null}
			{holderModal}
		</section>
	);
}
