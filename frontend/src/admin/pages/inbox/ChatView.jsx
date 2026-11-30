import {
	ArrowLeftOutlined,
	CheckOutlined,
	CloseOutlined,
	ControlOutlined,
	EditOutlined,
	MessageOutlined,
	PaperClipOutlined,
	PauseOutlined,
	PlayCircleOutlined,
	RollbackOutlined,
	SendOutlined,
} from "@ant-design/icons";
import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from "react";
import { useNavigate } from "react-router-dom";
import {
	PvAlert,
	PvAvatar,
	PvButton,
	PvEmpty,
	PvField,
	PvIconButton,
	PvPopover,
	PvSegmented,
	PvSpin,
	PvTag,
	PvTextarea,
	PvUpload,
	pvMessage,
} from "@/ui";
import {
	useComposePigeonReply,
	useMarkPigeonPersonRead,
	useMarkPigeonRead,
	usePigeonComposedReady,
	usePigeonConnections,
	usePigeonConversation,
	usePigeonConversationAccess,
	usePigeonItems,
	usePigeonPersonChat,
	usePigeonPersonItems,
	useReactPigeonItem,
	useResumePigeonAuto,
	useResumePigeonPersonAuto,
	useSendPigeonFile,
	useSendPigeonMessage,
	useSetPigeonContactSwitches,
	useSetPigeonConversationInstructions,
	useSetPigeonConversationSwitches,
	useTakePigeonComposed,
} from "../../../queries";
import useChatDockStore from "../../../store/chatDockStore";
import { formatDate, formatTime } from "../../../utils/dateTime";
import { MediaWords, Place, Quote, ReactButton, Words } from "./ChatParts";
import {
	firstChannel,
	mediaPlaces,
	mediaWords,
	quoteOf,
	reactionsOn,
	repliesOn,
} from "./chatText";
import EmailActions from "./EmailActions";
import EmailFrame from "./EmailFrame";
import InboxMedia from "./InboxMedia";
import { ContactDrawer } from "./InboxPeople";
import Instructions from "./Instructions";
import {
	ALERT_HINT,
	ALERT_OPTIONS,
	accountsOf,
	bodyText,
	channelLabel,
	channelTone,
	errorText,
	initials,
	mediaFiles,
	mediaLinks,
	ON_ITS_OWN,
	REPLY_OPTIONS,
	reactionGroups,
	senderLabel,
	withInherit,
} from "./inboxText";
import { arrived, localItem, outboxEntry } from "./outbox";
import PigeonCards from "./PigeonCards";
import SentBy from "./SentBy";
import SwitchInfo from "./SwitchInfo";
import { senderColor } from "./senderColor";
import Used from "./Used";
import Working from "./Working";

// What the channels take in one file (the vault's limit too).
const MAX_SEND_BYTES = 95 * 1024 * 1024;

// Replies on their own in a chat's bar, as on the phone: the word is their
// state, the icon what a click does. `mode`: smart or auto, what answers here
// (or what was paused).
//   AUTO ⏸   they answer here (SMART for smart); pauses them (the chat's
//            replies to ask)
//   PAUSED ▶ you paused them; puts auto back
//   11:25 ▶  paused a while because you wrote here (`until`); back now
function AutoPill({
	mode = "auto",
	until,
	off,
	onPause,
	onPlay,
	onResume,
	busy,
}) {
	const [, tick] = useState(0);
	// the timed pause ends without a refetch
	useEffect(() => {
		const left = until ? new Date(until) - Date.now() : 0;
		if (left <= 0) return;
		const t = setTimeout(() => tick((n) => n + 1), left + 500);
		return () => clearTimeout(t);
	}, [until]);
	const timed = !off && !!until && new Date(until) > Date.now();
	const view = off
		? {
				tone: "is-paused",
				icon: <PlayCircleOutlined />,
				word: "PAUSED",
				label: "Auto replies paused by you: turn them back on",
				onClick: onPlay,
			}
		: timed
			? {
					tone: "is-timed",
					icon: <PlayCircleOutlined />,
					word: formatTime(until),
					label: `Auto replies paused until ${formatTime(until)} because you wrote here: resume them now`,
					onClick: onResume,
				}
			: {
					tone: "is-auto",
					icon: <PauseOutlined />,
					word: mode.toUpperCase(),
					label: `${mode === "smart" ? "Smart" : "Auto"} replies on: pause them`,
					onClick: onPause,
				};
	return (
		<PvButton
			size="sm"
			className={`inbox-auto ${view.tone}`}
			icon={view.icon}
			loading={busy}
			title={view.label}
			aria-label={view.label}
			onClick={view.onClick}
		>
			{view.word}
		</PvButton>
	);
}

// A chat's messages and Pigeon's news, oldest first, with a day line whenever
// the day changes; the first message of a run has the tail. `outbox`: what's
// being sent (./outbox), in the chat at once, each until its message comes
// from the vault (with the message it answers over it).
function useTimeline(data, outbox) {
	return useMemo(() => {
		const items = [
			...(data?.items ?? []),
			...outbox
				.filter((e) => !arrived(e, data?.items))
				.map((e) => ({ ...localItem(e), quote: e.replyTo ?? null })),
		];
		const rows = [
			...items.map((i) => ({ type: "item", at: i.at, item: i })),
			...(data?.news ?? []).map((n) => ({ type: "news", at: n.at, news: n })),
		].sort((a, b) => new Date(a.at) - new Date(b.at));
		const out = [];
		let day = null;
		let prev = null;
		for (const r of rows) {
			const d = formatDate(r.at);
			if (d !== day) {
				out.push({ type: "day", key: `day-${d}`, label: d });
				day = d;
				prev = null;
			}
			const tail =
				r.type === "item" &&
				(prev?.type !== "item" ||
					prev.item.direction !== r.item.direction ||
					prev.item.sender !== r.item.sender);
			out.push({
				...r,
				tail,
				key: r.type === "item" ? r.item.id : `news-${r.news.id}`,
			});
			prev = r;
		}
		return out;
	}, [data, outbox]);
}

// A file on its way, in its bubble: a photo or video's picture, a file's
// name, and how much of it has gone up.
function Outgoing({ entry }) {
	const { file, preview, progress } = entry;
	return (
		<div className="inbox-outgoing">
			{preview ? (
				file.type.startsWith("video/") ? (
					<video src={preview} className="inbox-media-video" muted />
				) : (
					<img src={preview} alt={file.name} className="inbox-media-img" />
				)
			) : (
				<span className="inbox-media-file">
					<PaperClipOutlined /> {file.name}
				</span>
			)}
			{progress != null && progress < 1 ? (
				<div className="inbox-progress">
					<div style={{ width: `${Math.round(progress * 100)}%` }} />
				</div>
			) : null}
		</div>
	);
}

// `group`: more than one person writes here, so each message says who.
// `email`: it's an email, shown as it was sent.
// `channel`: where it came, when a person's chat mixes channels.
// `connector`: its channel's id.
// `tail`: the first of a run. `item.local`: it's on its way (./outbox): faded
// with one tick (two once the vault has it: SentBy); not sent, framed red,
// `onRetry` on a click.
// `onReply`: answer it (where the channel has that); `reactions`: the emoji
// that can go on it (chatText reactionsOn), `onReact(emoji)`. Both show on
// hover. `item.quote`: the message it answers, over its words; `onQuote(id)`:
// that one was clicked. `lit`: a click on its answer just showed it. `them`:
// who the chat is with, when it's one person's. `cards`: Pigeon's cards about
// it, under it.
function Message({
	item,
	group,
	senders,
	email,
	channel,
	connector,
	tail,
	onRetry,
	onReply,
	reactions: choices,
	onReact,
	onQuote,
	lit,
	them,
	cards,
	conversationId,
}) {
	const out = item.direction === "out";
	const local = item.local;
	const failed = local?.status === "failed";
	const [reacting, setReacting] = useState(false);
	const places = mediaPlaces(item.media, item.place);
	const words = mediaWords(item.media);
	const files = mediaFiles(item.media);
	const links = mediaLinks(item.media);
	const text = bodyText(item.body, item.media, places.length > 0);
	const body = text ? (
		<div className="inbox-msg-body">
			<Words text={text} mentions={item.mentions} senders={senders} />
		</div>
	) : null;
	const sender = group && !out ? senderLabel(item, senders) : null;
	const reactions = reactionGroups(item.reactions, senders);
	const quote = item.quote;
	const canReact = !!choices && !local && !!onReact;
	const canReply = !!onReply && !local;
	return (
		<div
			data-item={item.id}
			className={[
				"inbox-msg",
				out ? "is-out" : "is-in",
				item.author === "pigeon" && "is-pigeon",
				tail && "has-tail",
				local && !failed && "is-sending",
				failed && "is-failed",
				lit && "is-lit",
			]
				.filter(Boolean)
				.join(" ")}
		>
			<div className="inbox-msg-row">
				<div className={`inbox-bubble${email ? " is-email" : ""}`}>
					{sender ? (
						<div
							className="inbox-msg-sender"
							style={{ "--sender": senderColor(item.sender || sender) }}
						>
							{sender}
						</div>
					) : null}
					{item.subject ? (
						<div className="inbox-msg-subject">{item.subject}</div>
					) : null}
					{quote ? (
						<Quote
							quote={quote}
							senders={senders}
							them={them}
							onClick={
								quote.id && onQuote ? () => onQuote(quote.id) : undefined
							}
						/>
					) : null}
					<MediaWords words={words} />
					{places.map((p) => (
						<Place key={`${p.lat},${p.lng}`} place={p} />
					))}
					{links.map((l) => (
						<a
							key={l.url}
							className="inbox-shared"
							href={l.url}
							target="_blank"
							rel="noreferrer"
						>
							<span className="inbox-shared-name">▶ {l.name} ↗</span>
							{l.title ? (
								<span className="inbox-shared-title">{l.title}</span>
							) : null}
						</a>
					))}
					{local?.file ? (
						<Outgoing entry={local} />
					) : (
						<InboxMedia item={item.id} files={files} />
					)}
					{email && !local ? <EmailFrame id={item.id} fallback={body} /> : body}
					{email && !local ? <EmailActions item={item} /> : null}
					<div className="inbox-msg-meta">
						{channel ? (
							<span className="inbox-msg-channel">{channel} · </span>
						) : null}
						{local ? (
							failed ? null : (
								<CheckOutlined
									className="inbox-sent-by"
									aria-label="On its way"
								/>
							)
						) : (
							<SentBy item={item} connector={connector} />
						)}
						{formatTime(item.at)}
					</div>
					{out && !local ? <Used item={item} /> : null}
					{failed ? (
						<PvButton
							size="sm"
							variant="text"
							className="inbox-retry"
							title={local.error ?? undefined}
							onClick={onRetry}
						>
							Not sent · send it again
						</PvButton>
					) : null}
				</div>
				{canReply || canReact ? (
					<div className={`inbox-msg-actions${reacting ? " is-open" : ""}`}>
						{canReply ? (
							<PvIconButton
								size="sm"
								variant="ghost"
								icon={<RollbackOutlined />}
								label="Reply to this message"
								onClick={onReply}
							/>
						) : null}
						{canReact ? (
							<ReactButton
								choices={choices}
								current={item.reactions?.me?.emoji}
								onReact={onReact}
								onOpen={setReacting}
							/>
						) : null}
					</div>
				) : null}
			</div>
			{reactions.length ? (
				<div className="inbox-reactions">
					{reactions.map((r) => (
						<span
							key={r.emoji}
							className="inbox-reaction"
							title={r.who.join(", ")}
						>
							{r.emoji}
							{r.count > 1 ? <small>{r.count}</small> : null}
						</span>
					))}
				</div>
			) : null}
			{cards?.length ? (
				<PigeonCards
					cards={cards}
					conversationId={conversationId}
					className="inbox-msg-cards"
				/>
			) : null}
		</div>
	);
}

// The switches: may Pigeon reply here, and how it rings. A person's are theirs
// on every channel; a group's its own.
function Switches({ switches, onSave, scope }) {
	const reply = switches.reply_own ?? "inherit";
	const alerts = switches.alerts_own ?? "inherit";
	return (
		<div className="inbox-switches">
			<PvField
				label={
					<>
						Pigeon's replies {scope}
						<SwitchInfo kind="reply" />
					</>
				}
				as="div"
				hint={
					ON_ITS_OWN.includes(reply) && !switches.auto_enabled
						? "Auto is switched off in the Inbox's settings: it asks instead."
						: undefined
				}
			>
				<PvSegmented
					size="sm"
					options={withInherit(REPLY_OPTIONS, switches.reply)}
					value={reply}
					onChange={(v) => onSave({ reply: v })}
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
				hint={ALERT_HINT[alerts === "inherit" ? switches.alerts : alerts]}
			>
				<PvSegmented
					size="sm"
					options={withInherit(ALERT_OPTIONS, switches.alerts)}
					value={alerts}
					onChange={(v) => onSave({ alerts: v })}
				/>
			</PvField>
		</div>
	);
}

// A group chat's own instructions for Pigeon (a person's are on their page).
// `open`: the switches are showing, so they're asked for.
function ChatInstructions({ id, open }) {
	const access = usePigeonConversationAccess(id, open);
	const save = useSetPigeonConversationInstructions();
	const d = access.data;
	// a vault from before the instructions has no such key
	if (!d || d.instructions === undefined) return null;
	return (
		<div className="inbox-chat-instructions">
			<Instructions
				label="Your instructions here"
				value={d.instructions}
				hint="Your own words for Pigeon in this chat: how to write, what to do. They come before your instructions for every chat (Settings)."
				placeholder="Always answer in English, short and warm"
				saving={save.isPending}
				onSave={(instructions, options) =>
					save.mutate({ id, instructions }, options)
				}
			/>
		</div>
	);
}

const unique = (xs) => [...new Set(xs)];
// no cards (the same array every time)
const NONE = [];

// A chat: a person's (`person`: all their threads, every channel, as one) or a
// thread's of its own (`id`: a group). A thread that is a person's opens their
// chat instead.
export default function ChatView({ id, person }) {
	const navigate = useNavigate();
	const threadChat = usePigeonConversation(person ? null : id);
	const personChat = usePigeonPersonChat(person);
	const { data, isLoading, error } = person ? personChat : threadChat;
	const [channel, setChannel] = useState("");
	const [account, setAccount] = useState("");
	const connections = usePigeonConnections().data ?? [];
	const conv = data?.conversation;
	const threads = person ? (data?.threads ?? []) : conv ? [conv] : [];
	const channels = unique(threads.map((t) => t.connector));
	// their accounts on a channel (./inboxText accountsOf): our mailbox behind
	// a Gmail thread names its account
	const mailbox = (k) => connections.find((c) => c.id === k)?.account;
	const accounts = (c) => accountsOf(threads, c, mailbox);
	const chosen = channel
		? accounts(channel).find((a) => a.key === account)
		: undefined;
	const threadItems = usePigeonItems(person ? null : id);
	// one account is one thread, asked for alone; a Gmail mailbox holds several,
	// so that channel's messages are narrowed here
	const personItems = usePigeonPersonItems(
		person,
		channel,
		chosen?.threads.length === 1 ? chosen.threads[0].id : "",
	);
	const items = person ? personItems : threadItems;
	const narrowTo =
		chosen?.threads.length > 1 ? chosen.threads.map((t) => t.id).join(",") : "";
	const listed = useMemo(() => {
		const d = items.data;
		if (!d || !narrowTo) return d;
		const ids = new Set(narrowTo.split(","));
		return { ...d, items: d.items.filter((i) => ids.has(i.conversation_id)) };
	}, [items.data, narrowTo]);
	// what's being sent (./outbox), and the files picked for the next send
	const [outbox, setOutbox] = useState([]);
	const [toSend, setToSend] = useState([]);
	const timeline = useTimeline(listed, outbox);
	const senders = listed?.senders;
	const group = useMemo(
		() =>
			!person &&
			new Set(
				(items.data?.items ?? [])
					.filter((i) => i.direction === "in" && i.sender)
					.map((i) => i.sender),
			).size > 1,
		[items.data, person],
	);
	// Pigeon's cards hang on the message each is about (`item_id`); the ones
	// about none, or one the chat doesn't show (further back, another channel),
	// are behind a line under the chat
	const cards = data?.cards;
	const { marked, loose } = useMemo(() => {
		const here = new Set(
			timeline.filter((r) => r.type === "item").map((r) => r.key),
		);
		const marked = new Map();
		const loose = [];
		for (const k of cards ?? []) {
			if (!k.item_id || !here.has(k.item_id)) loose.push(k);
			else marked.set(k.item_id, [...(marked.get(k.item_id) ?? []), k]);
		}
		return { marked, loose };
	}, [cards, timeline]);
	const [looseOpen, setLooseOpen] = useState(false);
	const markRead = useMarkPigeonRead();
	const markPersonRead = useMarkPigeonPersonRead();
	const setThreadSwitches = useSetPigeonConversationSwitches();
	const setPersonSwitches = useSetPigeonContactSwitches();
	const send = useSendPigeonMessage();
	const sendFile = useSendPigeonFile();
	const react = useReactPigeonItem();
	const resume = useResumePigeonAuto();
	const personResume = useResumePigeonPersonAuto();
	const draft = useComposePigeonReply();
	const takeComposed = useTakePigeonComposed();
	const askPiuma = useChatDockStore((s) => s.askPiuma);

	const [text, setText] = useState("");
	const [switchesOpen, setSwitchesOpen] = useState(false);
	const [personOpen, setPersonOpen] = useState(false);
	// what the pill paused: smart or auto, back on play
	const [pausedFrom, setPausedFrom] = useState(null);
	// the message being answered: over the box until the answer is sent, or
	// it's taken off
	const [answering, setAnswering] = useState(null);
	// the message a click on its answer just showed, lit for a moment
	const [lit, setLit] = useState(null);
	const switchesRef = useRef(null);
	const scrollRef = useRef(null);
	const stickRef = useRef(true);
	const composerRef = useRef(null);
	// the chat's channel was picked (by its opening, or by you)
	const pickedRef = useRef(false);

	// which of their accounts a thread is, as its chip says it
	const nameOf = (t) =>
		accounts(t?.connector).find((a) => a.threads.includes(t))?.label ?? "";
	// where a reply goes: the thread of the message it answers, else the
	// channel shown (the chips on top), the account chosen in it, else that
	// channel's newest thread (which is how it went when an account could not
	// be chosen at all)
	const answered =
		answering && threads.find((t) => t.id === answering.conversation_id);
	const replyOn =
		answered?.connector ||
		channel ||
		listed?.items?.at(-1)?.connector ||
		conv?.connector ||
		channels[0];
	const thread =
		answered ||
		chosen?.threads[0] ||
		(threads.find((t) => t.connector === replyOn) ?? conv);
	const tid = thread?.id;
	const unread = person
		? data?.unread
		: conv?.last_in_at &&
			(!conv.read_at || new Date(conv.last_in_at) > new Date(conv.read_at));

	// A thread that is someone's opens as their chat.
	// biome-ignore lint/correctness/useExhaustiveDependencies: on the thread's person only
	useEffect(() => {
		if (!person && conv?.contact_id)
			navigate(`/inbox/p/${conv.contact_id}`, { replace: true });
	}, [person, conv?.contact_id]);

	// Opening the chat reads what came in.
	// biome-ignore lint/correctness/useExhaustiveDependencies: once per new message in, not per mutation object
	useEffect(() => {
		if (!unread) return;
		if (person) markPersonRead.mutate(person);
		else if (id) markRead.mutate(id);
	}, [id, person, unread]);

	// Pigeon's words for the box: the vault writes them whatever the page does
	// meanwhile and keeps them until they're taken: when the live stream says
	// they're ready, when the chat opens, and every few seconds while waiting
	// (a word from the stream can be missed). Not while the asking itself is on
	// its way; a chat left meanwhile doesn't take them.
	const [waiting, setWaiting] = useState(false);
	const drafting = useRef(false);
	drafting.current = draft.isPending;
	const asks = useRef(0);
	const tidRef = useRef(tid);
	tidRef.current = tid;
	const ready = usePigeonComposedReady(tid);
	const take = takeComposed.mutateAsync;
	const pickUp = useCallback(async () => {
		if (!tid || drafting.current) return;
		const asked = asks.current;
		const r = await take(tid).catch(() => null);
		if (!r || tidRef.current !== tid) return;
		if (r.text) setText(r.text);
		else if (r.error) pvMessage.error(r.error);
		// asked again meanwhile: this answer is from before, the next one says
		if (drafting.current || asked !== asks.current) return;
		setWaiting(!!r.writing);
	}, [tid, take]);

	// A new chat starts with an empty composer, every channel shown, at the bottom.
	// biome-ignore lint/correctness/useExhaustiveDependencies: runs when the chat changes
	useEffect(() => {
		setText("");
		setPersonOpen(false);
		setChannel("");
		setAccount("");
		setToSend([]);
		setOutbox([]);
		setAnswering(null);
		setLooseOpen(false);
		setWaiting(false);
		asks.current += 1;
		pickedRef.current = false;
		stickRef.current = true;
	}, [id, person]);

	// A person's chat opens on the channel they last wrote on.
	useEffect(() => {
		if (pickedRef.current || !person || !data?.threads) return;
		pickedRef.current = true;
		const first = firstChannel(data.threads);
		if (first) setChannel(first);
	}, [person, data?.threads]);

	// biome-ignore lint/correctness/useExhaustiveDependencies: again when the stream says they're ready
	useEffect(() => {
		pickUp();
	}, [pickUp, ready]);
	useEffect(() => {
		if (!waiting) return;
		const t = setInterval(pickUp, 3000);
		return () => clearInterval(t);
	}, [waiting, pickUp]);

	// the message a click on its answer showed goes back to normal
	useEffect(() => {
		if (!lit) return;
		const t = setTimeout(() => setLit(null), 1500);
		return () => clearTimeout(t);
	}, [lit]);

	// Stay at the bottom as messages come in, unless the user scrolled up.
	// biome-ignore lint/correctness/useExhaustiveDependencies: runs when messages or cards change
	useLayoutEffect(() => {
		const el = scrollRef.current;
		if (el && stickRef.current) el.scrollTop = el.scrollHeight;
	}, [timeline, data?.cards, looseOpen]);

	const onScroll = (e) => {
		const el = e.currentTarget;
		stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
	};

	if (isLoading) return <PvSpin block label="loading…" />;
	if (error || !conv)
		return (
			<div className="inbox-blank">
				<PvEmpty
					description={error ? errorText(error) : "This chat is gone."}
				/>
			</div>
		);

	const fail = (e) => pvMessage.error(errorText(e));
	const patchOut = (key, p) =>
		setOutbox((o) => o.map((e) => (e.key === key ? { ...e, ...p } : e)));
	// one entry goes: its text, or its file with the text as the caption; it
	// stays in the chat until its message comes from the vault
	const deliver = async (entry) => {
		patchOut(entry.key, { status: "sending", progress: 0, error: null });
		try {
			if (entry.file)
				await sendFile.mutateAsync({
					id: entry.thread,
					file: entry.file,
					caption: entry.text,
					replyTo: entry.replyTo?.id,
					onProgress: (p) => patchOut(entry.key, { progress: p }),
				});
			else
				await send.mutateAsync({
					id: entry.thread,
					text: entry.text,
					replyTo: entry.replyTo?.id,
				});
			// it shows until its message comes (above); a message the vault words
			// differently isn't kept doubled past a while
			setTimeout(
				() => setOutbox((o) => o.filter((e) => e.key !== entry.key)),
				20 * 1000,
			);
		} catch (e) {
			patchOut(entry.key, { status: "failed", error: errorText(e) });
		}
	};
	// the box empties at once; files go one after the other (a video takes a
	// while), the text as the first one's caption; the first is the one that
	// answers
	const onSend = () => {
		const t = text.trim();
		if ((!t && !toSend.length) || !tid) return;
		stickRef.current = true;
		const replyTo = answering ? quoteOf(answering) : null;
		const entries = toSend.length
			? toSend.map((file, i) => ({
					...outboxEntry({
						thread: tid,
						connector: replyOn,
						file,
						text: i === 0 ? t : "",
					}),
					replyTo: i === 0 ? replyTo : null,
				}))
			: [
					{
						...outboxEntry({ thread: tid, connector: replyOn, text: t }),
						replyTo,
					},
				];
		setText("");
		setToSend([]);
		setAnswering(null);
		setOutbox((o) => [...o, ...entries]);
		(async () => {
			for (const e of entries) await deliver(e);
		})();
	};

	// Pigeon writes the reply into the box (what you typed is what it follows);
	// you send it, or change it first. The asking is answered at once; the
	// words come when they're written (above).
	const onDraft = () => {
		if (!tid) return;
		stickRef.current = true;
		asks.current += 1;
		setWaiting(true);
		draft.mutate(
			{ id: tid, instructions: text.trim() },
			{
				// a vault from before answers with the words themselves
				onSuccess: (d) => {
					if (!d?.text) return;
					setWaiting(false);
					setText(d.text);
				},
				onError: (e) => {
					// refused: said. No answer: it may have reached the vault all the
					// same, which then tells where it is
					if (e?.response) {
						setWaiting(false);
						fail(e);
					} else setTimeout(pickUp, 1500);
				},
			},
		);
	};

	// Photos, videos and files picked: over the box until Send (a click there
	// takes one off).
	const onFiles = (files) => {
		const big = files.filter((f) => f.size > MAX_SEND_BYTES);
		if (big.length)
			pvMessage.error(
				`${big.map((f) => f.name).join(", ")}: over ${MAX_SEND_BYTES >> 20} MB`,
			);
		setToSend((p) => [...p, ...files.filter((f) => !big.includes(f))]);
	};

	// A click on what a message answers: that one comes into view, lit.
	const showMessage = (qid) => {
		const el = scrollRef.current?.querySelector(
			`[data-item="${CSS.escape(qid)}"]`,
		);
		if (!el) {
			pvMessage.info("It's further back in the chat");
			return;
		}
		stickRef.current = false;
		el.scrollIntoView({ block: "center", behavior: "smooth" });
		setLit(qid);
	};

	const sw = data.switches ?? {};
	// replies go on their own here, smart or auto (the pill shows them, paused or on)
	const replies = sw.reply_own ?? sw.reply;
	const autoOn = ON_ITS_OWN.includes(replies) && sw.auto_enabled;
	// paused from the pill: this chat's replies set to ask
	const pausedByMe = sw.reply_own === "ask" && sw.auto_enabled;
	const setSwitch = (patch) =>
		person
			? setPersonSwitches.mutate({ id: person, ...patch }, { onError: fail })
			: setThreadSwitches.mutate({ id, ...patch }, { onError: fail });
	const onResume = () =>
		(person ? personResume : resume).mutate(person ?? id, {
			onSuccess: () => pvMessage.success("Auto replies are back"),
			onError: fail,
		});

	// the chips are worth it when the chat mixes channels, or when a channel has
	// more than one account (where the accounts are picked)
	const mixed =
		person && (channels.length > 1 || threads.length > channels.length);
	// the channel and account the box writes on, said in its placeholder
	const writingOn =
		channel && accounts(channel).length > 1 && thread
			? `${channelLabel(replyOn)} · ${nameOf(thread)}`
			: mixed
				? channelLabel(replyOn)
				: "";
	// where a message came: its account when the channel has more than one, else
	// its channel when the chat mixes them
	const messageChannel = (item) => {
		const conn = item.connector ?? conv.connector;
		const t = threads.find((x) => x.id === item.conversation_id);
		if (t && accounts(conn).length > 1)
			return `${channelLabel(conn)} · ${nameOf(t)}`;
		return mixed && !channel ? channelLabel(conn) : null;
	};
	const contact = data.contact;
	const realName = person ? data.name : null;
	// one person's chat: theirs are all that person's
	const them = group ? null : data.with;
	const busyDrafting = draft.isPending || waiting;
	const face = data.avatar ? (
		<PvAvatar size={36} src={data.avatar} className="inbox-avatar" />
	) : (
		<PvAvatar size={36} tone={channelTone(thread?.connector)}>
			{initials(realName || data.with)}
		</PvAvatar>
	);
	const who = (
		<div className="inbox-chat-who">
			<div className="inbox-chat-name">{data.with}</div>
			<div className="inbox-chat-sub">
				{realName && realName !== data.with ? `${realName} · ` : ""}
				{channels.map(channelLabel).join(", ")}
				{!person && contact?.slug ? ` · @${contact.slug}` : ""}
				{contact?.relationship ? ` · ${contact.relationship}` : ""}
			</div>
		</div>
	);

	return (
		<section className="inbox-chat">
			<header className="inbox-chat-head">
				<PvIconButton
					to="/inbox"
					icon={<ArrowLeftOutlined />}
					label="Back to the chats"
					className="inbox-back"
				/>
				{person ? (
					// them, as on the phone: a click opens who they are, to change it
					<button
						type="button"
						className="inbox-chat-person"
						onClick={() => setPersonOpen(true)}
						title="Who they are, their notes and switches"
					>
						{face}
						{who}
					</button>
				) : (
					<>
						{data.avatar_photo ? (
							<a
								href={data.avatar_photo}
								target="_blank"
								rel="noreferrer"
								title="Their photo"
							>
								{face}
							</a>
						) : (
							face
						)}
						{who}
					</>
				)}
				<div className="inbox-chat-tools">
					{person ? null : (
						<span ref={switchesRef}>
							<PvIconButton
								icon={<ControlOutlined />}
								label="This chat's switches"
								active={switchesOpen}
								onClick={() => setSwitchesOpen((o) => !o)}
							/>
						</span>
					)}
					{autoOn || pausedByMe ? (
						<AutoPill
							mode={autoOn ? replies : (pausedFrom ?? "smart")}
							until={sw.auto_paused_until}
							off={pausedByMe}
							onPause={() => {
								setPausedFrom(replies);
								setSwitch({ reply: "ask" });
							}}
							// back to what was paused (smart when the chat opened paused)
							onPlay={() => setSwitch({ reply: pausedFrom ?? "smart" })}
							onResume={onResume}
							busy={
								resume.isPending ||
								personResume.isPending ||
								setThreadSwitches.isPending ||
								setPersonSwitches.isPending
							}
						/>
					) : null}
					<PvButton
						size="sm"
						variant="accent"
						icon={<MessageOutlined />}
						onClick={() => askPiuma({ id: tid, title: data.with })}
						title="Open Piuma with this chat attached"
					>
						Ask Piuma
					</PvButton>
				</div>
				<PvPopover
					open={switchesOpen}
					anchorRef={switchesRef}
					onClose={() => setSwitchesOpen(false)}
					align="end"
					width={360}
					title={person ? data.with : "This chat"}
				>
					<Switches
						switches={data.switches}
						scope={person ? "to them" : "here"}
						onSave={setSwitch}
					/>
					{person ? null : (
						<ChatInstructions key={id} id={id} open={switchesOpen} />
					)}
				</PvPopover>
			</header>
			{person ? (
				<ContactDrawer
					id={personOpen ? person : null}
					onClose={() => setPersonOpen(false)}
					// merged into someone else: on to their chat
					onOpen={(other) => navigate(`/inbox/p/${other}`)}
				/>
			) : null}

			{mixed ? (
				<div className="inbox-chat-channels">
					<PvSegmented
						size="sm"
						options={[
							{ value: "", label: "All" },
							...channels.map((c) => ({ value: c, label: channelLabel(c) })),
						]}
						value={channel}
						onChange={(v) => {
							stickRef.current = true;
							pickedRef.current = true;
							setAccount("");
							setChannel(v);
						}}
					/>
				</div>
			) : null}

			{channel && accounts(channel).length > 1 ? (
				<div className="inbox-chat-channels inbox-chat-accounts">
					<PvSegmented
						size="sm"
						options={[
							{ value: "", label: `All ${channelLabel(channel)}` },
							...accounts(channel).map((a) => ({
								value: a.key,
								label: a.label,
							})),
						]}
						value={account}
						onChange={(v) => {
							stickRef.current = true;
							setAccount(v);
						}}
					/>
				</div>
			) : null}

			<div className="inbox-msgs" ref={scrollRef} onScroll={onScroll}>
				{items.hasNextPage ? (
					<div className="inbox-older">
						<PvButton
							size="sm"
							variant="ghost"
							loading={items.isFetchingNextPage}
							onClick={() => {
								stickRef.current = false;
								items.fetchNextPage();
							}}
						>
							Older messages
						</PvButton>
					</div>
				) : null}
				{items.isLoading ? <PvSpin block /> : null}
				{timeline.map((r) => {
					if (r.type === "day")
						return (
							<div key={r.key} className="inbox-day">
								<span>{r.label}</span>
							</div>
						);
					if (r.type === "news")
						return (
							<div key={r.key} className="inbox-news">
								{r.news.url ? (
									<a href={r.news.url} target="_blank" rel="noreferrer">
										{r.news.text}
									</a>
								) : (
									r.news.text
								)}
							</div>
						);
					const conn = r.item.connector ?? conv.connector;
					return (
						<Message
							key={r.key}
							item={r.item}
							group={group}
							senders={senders}
							channel={messageChannel(r.item)}
							connector={conn}
							email={conn === "gmail"}
							tail={r.tail}
							onRetry={r.item.local ? () => deliver(r.item.local) : undefined}
							onReply={
								repliesOn(conn)
									? () => {
											setAnswering(r.item);
											composerRef.current?.focus();
										}
									: undefined
							}
							reactions={reactionsOn(conn)}
							onReact={(emoji) =>
								react.mutate({ item: r.item.id, emoji }, { onError: fail })
							}
							onQuote={showMessage}
							lit={lit === r.item.id}
							them={them}
							cards={marked.get(r.item.id) ?? NONE}
							conversationId={r.item.conversation_id ?? tid}
						/>
					);
				})}
				{loose.length ? (
					<div className="inbox-loose">
						<PvButton
							size="sm"
							variant="ghost"
							plain
							className="inbox-loose-line"
							aria-expanded={looseOpen}
							onClick={() => {
								stickRef.current = !looseOpen;
								setLooseOpen((o) => !o);
							}}
						>
							🕊 Pigeon has {loose.length === 1 ? "one" : loose.length}
							{marked.size ? " more" : ""} for you {looseOpen ? "▴" : "▾"}
						</PvButton>
						{looseOpen ? (
							<PigeonCards cards={loose} conversationId={tid} />
						) : null}
					</div>
				) : null}
				<Working
					threads={threads.map((t) => t.id)}
					seed={data.working}
					on={autoOn}
				/>
			</div>

			{thread?.window_until && new Date(thread.window_until) < new Date() ? (
				<PvAlert type="warning" title="The reply window is closed">
					{accounts(thread.connector).length > 1
						? nameOf(thread)
						: channelLabel(thread.connector)}{" "}
					only takes a reply within its window after their last message.
				</PvAlert>
			) : null}

			{answering ? (
				<div className="inbox-answering">
					<RollbackOutlined className="inbox-answering-mark" />
					<Quote
						quote={quoteOf(answering)}
						senders={senders}
						them={them}
						compact
					/>
					<PvIconButton
						size="sm"
						variant="ghost"
						icon={<CloseOutlined />}
						label="Don't answer this message"
						onClick={() => setAnswering(null)}
					/>
				</div>
			) : null}
			{toSend.length ? (
				<div className="inbox-picked">
					{toSend.map((f, i) => (
						<PvTag
							// biome-ignore lint/suspicious/noArrayIndexKey: the picked list only grows or loses one
							key={`${f.name}-${i}`}
							onRemove={() => setToSend((p) => p.filter((_, j) => j !== i))}
						>
							<PaperClipOutlined /> {f.name}
						</PvTag>
					))}
				</div>
			) : null}
			<footer className="inbox-composer">
				{/* one box: attach, the words, Pigeon's pen, send */}
				<div className="inbox-composer-box">
					<PvUpload multiple onFiles={onFiles}>
						<PvIconButton
							variant="ghost"
							icon={<PaperClipOutlined />}
							label="Photos, videos or files (what you type is the caption)"
						/>
					</PvUpload>
					<PvTextarea
						ref={composerRef}
						autoSize
						maxHeight={200}
						rows={1}
						variant="bare"
						className="inbox-composer-text"
						value={text}
						onChange={(e) => setText(e.target.value)}
						// a pasted screenshot or file joins the ones picked; text pastes as text
						onPaste={(e) => {
							const files = [...e.clipboardData.files];
							if (!files.length) return;
							e.preventDefault();
							onFiles(files);
						}}
						onKeyDown={(e) => {
							if (e.key === "Enter" && !e.shiftKey) {
								e.preventDefault();
								onSend();
							} else if (e.key === "Escape" && answering) {
								setAnswering(null);
							}
						}}
						placeholder={`Message ${data.with}${writingOn ? ` on ${writingOn}` : ""}…`}
						aria-label="Your message"
					/>
					<PvIconButton
						variant="ghost"
						icon={<EditOutlined />}
						label={
							text.trim()
								? "Pigeon writes it, following what you typed"
								: "Pigeon writes a reply (type what it should say first, if you like)"
						}
						disabled={busyDrafting}
						onClick={onDraft}
					/>
					<PvIconButton
						variant="accent"
						icon={<SendOutlined />}
						label="Send, as you"
						disabled={!text.trim() && !toSend.length}
						onClick={onSend}
					/>
				</div>
			</footer>
			{busyDrafting ? (
				<div className="inbox-writing">🕊 Pigeon is writing…</div>
			) : null}
		</section>
	);
}
