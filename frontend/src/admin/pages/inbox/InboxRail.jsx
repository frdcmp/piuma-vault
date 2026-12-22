import {
	ApartmentOutlined,
	KeyOutlined,
	SearchOutlined,
	SettingOutlined,
	TeamOutlined,
} from "@ant-design/icons";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";
import {
	PvAvatar,
	PvIconButton,
	PvInput,
	PvSegmented,
	PvSelect,
	PvSpin,
} from "@/ui";
import { usePigeonChats, usePigeonGeneral } from "../../../queries";
import { timeAgo } from "../../../utils/dateTime";
import { previewOf } from "./chatText";
import { AwayButton, AwayStrip } from "./InboxAway";
import { SharingStrip } from "./InboxSharing";
import { channelLabel, channelTone, initials } from "./inboxText";
import LabelIcon from "./LabelIcon";
import { PigeonMark } from "./SentBy";

const FILTERS = [
	{ value: "all", label: "All" },
	{ value: "needs", label: "Needs you" },
];

const CHANNELS = [
	{ value: "", label: "Every channel" },
	{ value: "whatsapp", label: "WhatsApp" },
	{ value: "line", label: "LINE" },
	{ value: "instagram", label: "Instagram" },
	{ value: "gmail", label: "Gmail" },
];

// Where a chat opens: a person's (all their channels), else the group's own.
export const chatPath = (c) =>
	c.contact_id
		? `/inbox/p/${c.contact_id}`
		: `/inbox/${c.conversation_id ?? c.latest}`;

// A chat's last line: who wrote it (you, Pigeon) and its words; a photo, a
// voice message, a reel… as its icon and what it is, not "[image]" (an
// email's "[image: logo]" is its own words).
function Preview({ chat }) {
	const { icon, text } =
		chat.connector === "gmail"
			? { text: chat.preview }
			: previewOf(chat.preview);
	return (
		<>
			{chat.last_author === "me"
				? "You: "
				: chat.last_author === "pigeon"
					? "🕊 "
					: ""}
			{icon ? <LabelIcon name={icon} className="inbox-row-icon" /> : null}
			{text}
		</>
	);
}

// The latest of a list by `at` (Pigeon's news come oldest first, but needn't).
const latest = (list) =>
	list.reduce((a, x) => (!a || new Date(x.at) > new Date(a.at) ? x : a), null);

// The chat list, like a messenger, latest first: a chat per person (all their
// channels in one) and per group, and Pigeon's own among them by its latest
// news or card (what waits for you, from every chat); more loading as it
// scrolls. Search by @slug, name or title; narrow to a channel (not Pigeon's
// own: it has none).
export default function InboxRail({ activeKey, page }) {
	const [raw, setRaw] = useState("");
	const [q, setQ] = useState("");
	const [filter, setFilter] = useState("all");
	const [channel, setChannel] = useState("");

	useEffect(() => {
		const t = setTimeout(() => setQ(raw.trim()), 220);
		return () => clearTimeout(t);
	}, [raw]);

	const params = {
		...(filter === "needs" ? { filter: "needs" } : {}),
		...(channel ? { connector: channel } : {}),
		...(q ? { q } : {}),
	};
	const {
		data: chats = [],
		isLoading,
		hasNextPage,
		isFetchingNextPage,
		fetchNextPage,
	} = usePigeonChats(params);
	const { data: general } = usePigeonGeneral();
	const generalCards = general?.cards?.length ?? 0;
	const lastNews = latest(general?.news ?? []);
	const generalAt = latest([
		...(lastNews ? [lastNews] : []),
		...(general?.cards ?? []).map((k) => ({ at: k.created_at })),
	])?.at;
	// in the whole list, and among what needs you while something of it waits
	const whole =
		!q &&
		!channel &&
		(filter === "all" || (filter === "needs" && generalCards));

	// Pigeon's is a chat like the others: placed by its latest news or card
	const rows = useMemo(() => {
		if (!whole || !general) return chats;
		const row = { key: "general", general: true, last_item_at: generalAt };
		const at = generalAt ? new Date(generalAt) : null;
		const i = at ? chats.findIndex((x) => new Date(x.last_item_at) < at) : -1;
		return i < 0
			? [...chats, row]
			: [...chats.slice(0, i), row, ...chats.slice(i)];
	}, [chats, whole, general, generalAt]);

	const onScroll = useCallback(
		(e) => {
			if (!hasNextPage || isFetchingNextPage) return;
			const el = e.currentTarget;
			if (el.scrollHeight - el.scrollTop - el.clientHeight < 240)
				fetchNextPage();
		},
		[hasNextPage, isFetchingNextPage, fetchNextPage],
	);

	return (
		<aside className="inbox-side">
			<div className="inbox-side-head">
				<Link to="/inbox" className="inbox-brand">
					<span className="inbox-brand-dot" />
					inbox
				</Link>
				<AwayButton />
				<PvIconButton
					to="/inbox/people"
					icon={<TeamOutlined />}
					label="People"
					active={page === "people"}
				/>
				<PvIconButton
					to="/inbox/rules"
					icon={<ApartmentOutlined />}
					label="Rules"
					active={page === "rules"}
				/>
				<PvIconButton
					to="/inbox/access"
					icon={<KeyOutlined />}
					label="Access: what Pigeon may tell"
					active={page === "access"}
				/>
				<PvIconButton
					to="/inbox/settings"
					icon={<SettingOutlined />}
					label="Settings"
					active={page === "settings"}
				/>
			</div>
			<AwayStrip />
			<SharingStrip />

			<div className="inbox-side-tools">
				<PvInput
					size="sm"
					value={raw}
					onChange={(e) => setRaw(e.target.value)}
					placeholder="Search chats or @someone…"
					aria-label="Search chats"
					prefix={<SearchOutlined />}
					suffix={
						raw ? (
							<PvIconButton
								variant="ghost-danger"
								size="sm"
								icon="×"
								label="Clear search"
								onClick={() => setRaw("")}
							/>
						) : null
					}
				/>
				<PvSegmented
					size="sm"
					block
					options={FILTERS}
					value={filter}
					onChange={setFilter}
				/>
				{/* a list, not a row of buttons: the channels don't fit in the rail side by side */}
				<PvSelect
					size="sm"
					aria-label="Channel"
					options={CHANNELS}
					value={channel}
					onChange={(v) => setChannel(v ?? "")}
				/>
			</div>

			<div className="inbox-list" onScroll={onScroll}>
				{isLoading ? (
					<PvSpin block label="loading…" />
				) : rows.length === 0 ? (
					<div className="inbox-list-empty">
						{q
							? "No chats match."
							: filter === "needs"
								? "Nothing needs you."
								: "No chats yet: connect a channel in Settings."}
					</div>
				) : (
					rows.map((c) =>
						c.general ? (
							<Link
								key="general"
								to="/inbox/general"
								className={`inbox-row${page === "general" ? " is-active" : ""}`}
							>
								<PvAvatar size={36} tone="accent">
									<PigeonMark />
								</PvAvatar>
								<span className="inbox-row-main">
									<span className="inbox-row-top">
										<span className="inbox-row-name">Pigeon</span>
										{c.last_item_at ? (
											<span className="inbox-row-time">
												{timeAgo(c.last_item_at)}
											</span>
										) : null}
									</span>
									<span className="inbox-row-preview">
										{lastNews?.text ?? "What waits for you, and Pigeon's news"}
									</span>
								</span>
								{generalCards ? (
									<span className="inbox-badge">{generalCards}</span>
								) : null}
							</Link>
						) : (
							<Link
								key={c.key}
								to={chatPath(c)}
								className={`inbox-row${c.key === activeKey ? " is-active" : ""}${
									c.unread ? " is-unread" : ""
								}`}
							>
								<PvAvatar
									size={36}
									tone={channelTone(c.connector)}
									src={c.avatar ?? undefined}
									className="inbox-avatar"
								>
									{initials(c.name || c.with)}
								</PvAvatar>
								<span className="inbox-row-main">
									<span className="inbox-row-top">
										<span className="inbox-row-name">
											{c.with}
											{c.slug && c.name ? (
												<span className="inbox-row-realname"> {c.name}</span>
											) : null}
										</span>
										<span className="inbox-row-time">
											{timeAgo(c.last_item_at)}
										</span>
									</span>
									<span className="inbox-row-preview">
										<span className="inbox-row-channel">
											{(c.connectors?.length > 1 ? c.connectors : [c.connector])
												.map(channelLabel)
												.join(" · ")}
										</span>
										<Preview chat={c} />
									</span>
								</span>
								{c.cards ? (
									<span
										className={`inbox-badge${c.attention ? " is-hot" : ""}`}
										title={
											c.attention
												? `Needs you: ${c.attention}`
												: "Cards waiting"
										}
									>
										{c.cards}
									</span>
								) : c.unread ? (
									<span className="inbox-dot" role="img" aria-label="Unread" />
								) : null}
							</Link>
						),
					)
				)}
				{isFetchingNextPage ? <PvSpin block /> : null}
			</div>
		</aside>
	);
}
