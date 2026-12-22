import {
	ApiOutlined,
	AudioOutlined,
	BookOutlined,
	CalendarOutlined,
	CheckSquareOutlined,
	FileTextOutlined,
	FolderOpenOutlined,
	HeartOutlined,
	InboxOutlined,
	KeyOutlined,
	MessageOutlined,
	PlusOutlined,
	QuestionCircleOutlined,
	SearchOutlined,
	SettingOutlined,
	UserOutlined,
} from "@ant-design/icons";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useNavigate } from "react-router-dom";
import { PvInput, PvSpin } from "@/ui";
import { useAskNotes, useNotes, useSearchNotes } from "../../queries";
import useSearchStore from "../../store/searchStore";
import { timeAgo } from "../../utils/dateTime";
import AskAnswer from "./AskAnswer";
import "./SearchPalette.css";

// Ctrl/Cmd+K, everywhere: the notes (recent ones first, then by words and
// meaning), a question asked of them, and the app's pages.

const PAGES = [
	{ icon: <BookOutlined />, label: "Notes", to: "/notes", words: "vault home" },
	{
		icon: <CheckSquareOutlined />,
		label: "Tasks",
		to: "/tasks",
		words: "todo",
	},
	{
		icon: <CalendarOutlined />,
		label: "Calendar",
		to: "/calendar",
		words: "events agenda",
	},
	{
		icon: <InboxOutlined />,
		label: "Inbox",
		to: "/inbox",
		words: "pigeon whatsapp mail",
	},
	{
		icon: <AudioOutlined />,
		label: "Recorder",
		to: "/recorder",
		words: "record meeting voice",
	},
	{
		icon: <AudioOutlined />,
		label: "Recordings",
		to: "/recorder/sessions",
		words: "sessions transcripts",
	},
	{ icon: <MessageOutlined />, label: "Chat", to: "/chat", words: "piuma ai" },
	{
		icon: <FolderOpenOutlined />,
		label: "Storage",
		to: "/storage",
		words: "files explorer",
	},
	{
		icon: <SettingOutlined />,
		label: "Settings",
		to: "/settings",
		words: "admin dashboard",
	},
	{
		icon: <KeyOutlined />,
		label: "API Keys",
		to: "/settings/api-keys",
		words: "tokens",
	},
	{
		icon: <ApiOutlined />,
		label: "Services",
		to: "/settings/services",
		words: "config",
	},
	{
		icon: <HeartOutlined />,
		label: "Health",
		to: "/settings/health",
		words: "status uptime",
	},
	{
		icon: <UserOutlined />,
		label: "Profile",
		to: "/settings/profile",
		words: "account me",
	},
	{ icon: <FileTextOutlined />, label: "Docs", to: "/docs", words: "help" },
];

const notePath = (n) => `/notes/${n.id}${n.anchor ? `#${n.anchor}` : ""}`;

// "Garden › Water" under the note's own title: "Water".
const section = (n) => n.heading_path?.split(" › ").slice(1).join(" › ");

function Palette({ onClose }) {
	const navigate = useNavigate();
	const [value, setValue] = useState("");
	const [index, setIndex] = useState(0);
	const inputRef = useRef(null);
	const listRef = useRef(null);
	const q = value.trim();

	const { notes: found, isLoading } = useSearchNotes(value);
	const { data: recent } = useNotes({ limit: 8 });
	const ask = useAskNotes();

	useEffect(() => {
		inputRef.current?.focus();
	}, []);

	const go = useCallback(
		(to, state) => {
			onClose();
			navigate(to, state ? { state } : undefined);
		},
		[navigate, onClose],
	);

	const groups = useMemo(() => {
		const note = (n) => ({
			key: n.id,
			icon: <FileTextOutlined />,
			label: n.title || "Untitled",
			section: section(n),
			html: n.headline,
			side: q ? n.folder : timeAgo(n.updated_at),
			run: () => go(notePath(n)),
		});
		const page = (p) => ({ ...p, key: p.to, side: p.to, run: () => go(p.to) });
		if (!q) {
			return [
				{ name: "Recent notes", items: (recent?.data ?? []).map(note) },
				{ name: "Pages", items: PAGES.map(page) },
			];
		}
		const low = q.toLowerCase();
		return [
			{ name: "Notes", items: found.map(note) },
			{
				name: "Pages",
				items: PAGES.filter((p) =>
					`${p.label} ${p.words}`.toLowerCase().includes(low),
				).map(page),
			},
			{
				name: "Do",
				items: [
					{
						key: "ask",
						icon: <QuestionCircleOutlined />,
						label: `Ask your notes: “${q}”`,
						run: () => ask.mutate(q),
					},
					{
						key: "new",
						icon: <PlusOutlined />,
						label: `New note “${q}”`,
						run: () => go("/notes/new", { title: q }),
					},
				],
			},
		].filter((g) => g.items.length);
	}, [q, found, recent, ask.mutate, go]);

	const flat = groups.flatMap((g) => g.items);
	const at = Math.min(index, Math.max(0, flat.length - 1));
	const asked = ask.isPending || ask.data || ask.error;

	const onKeyDown = (e) => {
		if (e.key === "Escape") {
			e.preventDefault();
			if (asked) ask.reset();
			else onClose();
		} else if (e.nativeEvent.isComposing || asked) {
			return;
		} else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
			e.preventDefault();
			const n = flat.length;
			if (n) setIndex((at + (e.key === "ArrowDown" ? 1 : n - 1)) % n);
		} else if (e.key === "Enter") {
			e.preventDefault();
			flat[at]?.run();
		}
	};

	// biome-ignore lint/correctness/useExhaustiveDependencies: scrolls when the active row moves
	useEffect(() => {
		listRef.current
			?.querySelector(".vp-search-item--active")
			?.scrollIntoView({ block: "nearest" });
	}, [at]);

	let row = -1;
	return createPortal(
		// biome-ignore lint/a11y/noStaticElementInteractions: overlay backdrop; Escape closes it
		<div
			className="vp-search-overlay"
			onMouseDown={(e) => {
				if (e.target === e.currentTarget) onClose();
			}}
			onKeyDown={onKeyDown}
		>
			<div
				className="vp-search"
				role="dialog"
				aria-modal="true"
				aria-label="Search"
			>
				<div className="vp-search-head">
					<SearchOutlined className="vp-search-icon" />
					<PvInput
						ref={inputRef}
						className="vp-search-input"
						placeholder="Search your notes, or ask them something…"
						value={value}
						onChange={(e) => {
							setValue(e.target.value);
							setIndex(0);
							if (asked) ask.reset();
						}}
					/>
					{isLoading && <PvSpin />}
					<button
						type="button"
						className="vp-search-esc"
						onClick={onClose}
						aria-label="Close"
					>
						ESC
					</button>
				</div>

				{asked ? (
					<AskAnswer ask={ask} onOpen={(s) => go(notePath(s))} />
				) : (
					<div className="vp-search-results" ref={listRef}>
						{groups.map((group) => (
							<div key={group.name}>
								<div className="vp-search-group">{group.name}</div>
								{group.items.map((item) => {
									row += 1;
									const i = row;
									return (
										<button
											key={item.key}
											type="button"
											className={`vp-search-item${i === at ? " vp-search-item--active" : ""}`}
											onMouseMove={() => setIndex(i)}
											onClick={item.run}
										>
											<span className="vp-search-item-icon">{item.icon}</span>
											<span className="vp-search-item-main">
												<span className="vp-search-item-label">
													{item.label}
													{item.section && (
														<span className="vp-search-item-section">
															{" "}
															› {item.section}
														</span>
													)}
												</span>
												{item.html && (
													<span
														className="vp-search-item-snippet"
														// biome-ignore lint/security/noDangerouslySetInnerHtml: escaped by the backend, only its own <b> survives (notes::search::headline)
														dangerouslySetInnerHTML={{ __html: item.html }}
													/>
												)}
											</span>
											<span className="vp-search-item-path">{item.side}</span>
										</button>
									);
								})}
							</div>
						))}
					</div>
				)}

				<div className="vp-search-footer">
					{asked ? (
						<span>
							<kbd>ESC</kbd> back to the search
						</span>
					) : (
						<>
							<span>
								<kbd>↑</kbd>
								<kbd>↓</kbd> to move
							</span>
							<span>
								<kbd>↵</kbd> to open
							</span>
							<span>
								<kbd>ESC</kbd> to close
							</span>
						</>
					)}
				</div>
			</div>
		</div>,
		document.body,
	);
}

export default function SearchPalette() {
	const open = useSearchStore((s) => s.open);
	const show = useSearchStore((s) => s.show);
	const hide = useSearchStore((s) => s.hide);

	useEffect(() => {
		const onKey = (e) => {
			if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
				e.preventDefault();
				show();
			}
		};
		window.addEventListener("keydown", onKey);
		return () => window.removeEventListener("keydown", onKey);
	}, [show]);

	return open ? <Palette onClose={hide} /> : null;
}
