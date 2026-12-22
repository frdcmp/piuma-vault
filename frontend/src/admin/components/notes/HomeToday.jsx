import { useMemo } from "react";
import { Link } from "react-router-dom";
import {
	useCalendarEvents,
	useNotes,
	usePigeonChats,
	usePigeonGeneral,
	useRecordings,
	useRecurringTasks,
	useTasks,
} from "../../../queries";
import { dueBucket, formatTime, timeAgo } from "../../../utils/dateTime";
import { noteAuthor } from "../../../utils/noteAuthor";
import { expandRecurrence } from "../../../utils/recurrence";
import { chatPath } from "../../pages/inbox/InboxRail";
import "./HomeToday.css";

function Panel({ title, to, query, rows, none }) {
	return (
		<section className="home-panel">
			<h2 className="home-panel-title">
				{to ? <Link to={to}>{title}</Link> : title}
			</h2>
			{rows.map((r) => (
				<Link
					key={r.key}
					to={r.to}
					className={`home-row${r.tone ? ` is-${r.tone}` : ""}`}
				>
					<span className="home-row-text">{r.text}</span>
					<span className="home-row-side">{r.side}</span>
				</Link>
			))}
			{query.isError ? (
				<p className="home-none">This couldn't be loaded.</p>
			) : (
				rows.length === 0 &&
				!query.isLoading && <p className="home-none">{none}</p>
			)}
		</section>
	);
}

function Changed() {
	const query = useNotes({ limit: 7 });
	const rows = (query.data?.data ?? []).map((n) => {
		const by = noteAuthor(n.updated_by);
		return {
			key: n.id,
			to: `/notes/${n.id}`,
			text: n.title || "Untitled",
			side: `${by && by !== "you" ? `${by}, ` : ""}${timeAgo(n.updated_at)}`,
		};
	});
	return (
		<Panel
			title="Changed lately"
			query={query}
			rows={rows}
			none="No notes yet."
		/>
	);
}

// Today where the reader is: what's late, then the day in order, then the
// repeating tasks not done yet.
function Today() {
	const { from, to } = useMemo(() => {
		const start = new Date();
		start.setHours(0, 0, 0, 0);
		const end = new Date(start);
		end.setDate(end.getDate() + 1);
		return { from: start.toISOString(), to: end.toISOString() };
	}, []);
	const events = useCalendarEvents({ from, to });
	const tasks = useTasks();
	const { data: repeating = [] } = useRecurringTasks();

	const today = (rrule, dtstart, until) =>
		expandRecurrence({
			rrule,
			dtstart,
			until,
			rangeStart: from,
			rangeEnd: from,
		})[0];
	const time = (at) => ({ at: new Date(at), side: formatTime(at) });
	const open = (tasks.data ?? []).filter(
		(t) => !t.done && !t.recurrence_id && t.due_at,
	);
	const task = (t) => ({
		key: t.id,
		to: `/tasks?task=${t.id}`,
		text: `☐ ${t.title}`,
	});

	const late = open
		.filter((t) => dueBucket(t.due_at) === "overdue")
		.map((t) => ({ ...task(t), side: "late", tone: "late" }));
	const day = [
		...(events.data ?? []).flatMap((e) => {
			const once = e.rrule ? today(e.rrule, e.starts_at) : true;
			if (!once) return [];
			const row = { key: e.id, to: `/calendar?event=${e.id}`, text: e.title };
			return e.all_day
				? { ...row, at: new Date(from), side: "all day" }
				: { ...row, ...time(once.at?.toDate() ?? e.starts_at) };
		}),
		...open
			.filter((t) => dueBucket(t.due_at) === "today")
			.map((t) => ({ ...task(t), ...time(t.due_at) })),
		...repeating.flatMap((r) => {
			const once = r.active && today(r.rrule, r.dtstart, r.until);
			const done = (tasks.data ?? []).some(
				(t) =>
					t.done &&
					t.recurrence_id === r.id &&
					t.occurrence_date === once?.date,
			);
			return once && !done
				? {
						key: r.id,
						to: "/tasks",
						text: `☐ ${r.title}`,
						...time(once.at.toDate()),
					}
				: [];
		}),
	].sort((a, b) => a.at - b.at);

	return (
		<Panel
			title="Today"
			to="/calendar"
			query={events.isError ? events : tasks}
			rows={[...late.slice(0, 3), ...day].slice(0, 8)}
			none="Nothing on today."
		/>
	);
}

function Waiting() {
	const chats = usePigeonChats({ filter: "needs" });
	const { data: general } = usePigeonGeneral();
	const own = general?.cards?.length ?? 0;
	const rows = [
		...(own
			? [
					{
						key: "pigeon",
						to: "/inbox/pigeon",
						text: "Pigeon asks you",
						side: own,
						tone: "asks",
					},
				]
			: []),
		...(chats.data ?? []).slice(0, 6).map((c) => ({
			key: c.key,
			to: chatPath(c),
			text: c.name,
			side: c.cards
				? c.cards === 1
					? "1 draft or question"
					: `${c.cards} drafts or questions`
				: timeAgo(c.last_item_at),
			tone: c.cards ? "asks" : null,
		})),
	];
	return (
		<Panel
			title="Waiting for you"
			to="/inbox"
			query={chats}
			rows={rows}
			none="Nobody is waiting."
		/>
	);
}

const minutes = (secs) =>
	secs ? `${Math.max(1, Math.round(secs / 60))} min, ` : "";

function Recordings() {
	const query = useRecordings();
	const list = Array.isArray(query.data) ? query.data : query.data?.data;
	const rows = (list ?? []).slice(0, 5).map((r) => ({
		key: r.id,
		// its summary once it's written
		to: r.final_note_id ? `/notes/${r.final_note_id}` : `/recorder/${r.id}`,
		text: r.title || "Recording",
		side: `${minutes(r.duration_secs)}${timeAgo(r.created_at)}`,
	}));
	return (
		<Panel
			title="Recordings"
			to="/recorder"
			query={query}
			rows={rows}
			none="Nothing recorded yet."
		/>
	);
}

// What's going on in the vault: the notes that changed and by whom, the day,
// who waits for an answer, the last recordings.
export default function HomeToday() {
	return (
		<div className="home-panels">
			<Changed />
			<Today />
			<Waiting />
			<Recordings />
		</div>
	);
}
