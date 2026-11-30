import { EnvironmentOutlined, SmileOutlined } from "@ant-design/icons";
import { useRef, useState } from "react";
import { Link } from "react-router-dom";
import { PvIconButton, PvInput, PvPopover } from "@/ui";
import { labelOf, linkParts, pictureOf, previewOf } from "./chatText";
import { senderLabel } from "./inboxText";
import LabelIcon from "./LabelIcon";
import { senderColor } from "./senderColor";

// A message's words: its web addresses open in a new tab; who it tags stands
// out, and opens the person when Pigeon knows them (you, and a number it
// doesn't, don't).
export function Words({ text, mentions, senders }) {
	const parts = linkParts(text, mentions);
	if (!parts.some((p) => p.url || p.mention)) return text;
	return parts.map((p) => {
		if (p.url)
			return (
				<a
					key={p.at}
					className="inbox-link"
					href={p.url}
					target="_blank"
					rel="noreferrer"
				>
					{p.text}
				</a>
			);
		if (!p.mention) return p.text;
		const person = p.mention.me ? null : senders?.[p.mention.phone]?.id;
		return person ? (
			<Link key={p.at} className="inbox-mention" to={`/inbox/p/${person}`}>
				{p.text}
			</Link>
		) : (
			<span
				key={p.at}
				className="inbox-mention"
				title={p.mention.phone || undefined}
			>
				{p.text}
			</span>
		);
	});
}

// What a message carries that isn't a file (a sticker, a voice message from
// before files were kept, a poll, a contact): its icon and its words.
export function MediaWords({ words }) {
	if (!words.length) return null;
	return (
		<div className="inbox-msg-media">
			{words.map((w, i) => {
				const { icon, text } = labelOf(w);
				return (
					// biome-ignore lint/suspicious/noArrayIndexKey: two stickers are told apart by their place
					<span key={`${i}:${w}`} className="inbox-media-word">
						<LabelIcon name={icon} /> {text}
					</span>
				);
			})}
		</div>
	);
}

// A place someone shared: its name when it has one, where it is; a click opens
// it on the map.
export function Place({ place }) {
	const at = `${place.lat},${place.lng}`;
	return (
		<a
			className="inbox-shared"
			href={`https://www.google.com/maps/search/?api=1&query=${at}`}
			target="_blank"
			rel="noreferrer"
		>
			<span className="inbox-shared-name">
				<EnvironmentOutlined /> {place.name ?? "Location"} ↗
			</span>
			<span className="inbox-shared-title">{at}</span>
		</a>
	);
}

// The message another one answers, over its words (and over the box while you
// write the answer): who wrote it, what it says, its photo small. `quote`:
// { id, mine, sender, sender_name, body, media } (an item's `quote`; chatText
// quoteOf for one of the chat's). `them`: who the chat is with, when it's one
// person's. `onClick`: shows the message.
export function Quote({ quote, senders, them, onClick, compact }) {
	const who = quote.mine ? "You" : senderLabel(quote, senders) || them;
	const { icon, text } = previewOf(quote.body);
	const picture = pictureOf(quote.media);
	const inner = (
		<>
			<span className="inbox-quote-words">
				{who ? <span className="inbox-quote-who">{who}</span> : null}
				<span className="inbox-quote-text">
					{icon ? <LabelIcon name={icon} /> : null} {text}
				</span>
			</span>
			{picture ? (
				<img src={picture} alt="" className="inbox-quote-pic" />
			) : null}
		</>
	);
	const props = {
		className: `inbox-quote${quote.mine ? " is-mine" : ""}${compact ? " is-compact" : ""}`,
		style: quote.mine
			? undefined
			: { "--sender": senderColor(quote.sender || who || "") },
	};
	return onClick ? (
		<button
			type="button"
			{...props}
			title="Show the message"
			aria-label={`Answers ${who ? `${who}: ` : ""}${text ?? ""}: show it`}
			onClick={onClick}
		>
			{inner}
		</button>
	) : (
		<div {...props}>{inner}</div>
	);
}

// The emoji to put on a message (chatText reactionsOn `choices`): yours stands
// out, a click on it takes it off; on WhatsApp any other is typed in.
export function ReactButton({ choices, current, onReact, onOpen }) {
	const ref = useRef(null);
	const [open, setOpen] = useState(false);
	const [typed, setTyped] = useState("");
	const quick =
		current && !choices.quick.includes(current)
			? [current, ...choices.quick]
			: choices.quick;
	const pick = (emoji) => {
		setOpen(false);
		setTyped("");
		onReact(emoji);
	};
	const toggle = () => {
		setOpen((o) => !o);
		onOpen?.(!open);
	};
	return (
		<>
			<span ref={ref}>
				<PvIconButton
					size="sm"
					variant="ghost"
					icon={<SmileOutlined />}
					label="React"
					active={open}
					onClick={toggle}
				/>
			</span>
			<PvPopover
				open={open}
				anchorRef={ref}
				onClose={() => {
					setOpen(false);
					onOpen?.(false);
				}}
			>
				<div className="inbox-react-bar">
					{quick.map((e) => (
						<PvIconButton
							key={e}
							size="sm"
							variant="ghost"
							icon={e}
							label={e === current ? `Take off ${e}` : `React ${e}`}
							active={e === current}
							className="inbox-react-emoji"
							onClick={() => pick(e === current ? "" : e)}
						/>
					))}
					{choices.any ? (
						<PvInput
							size="sm"
							className="inbox-react-other"
							value={typed}
							maxLength={12}
							onChange={(e) => setTyped(e.target.value)}
							onKeyDown={(e) => {
								if (e.key === "Enter" && typed.trim()) {
									e.preventDefault();
									pick(typed.trim());
								}
							}}
							placeholder="Other…"
							aria-label="Another emoji (Enter puts it)"
							suffix={null}
						/>
					) : null}
				</div>
			</PvPopover>
		</>
	);
}
