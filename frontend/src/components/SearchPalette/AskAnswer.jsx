import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { PvAlert, PvSpin } from "@/ui";
import { remarkWikiLinksAsText } from "../../utils/wikiLinks";

// What the notes answer to a question, and the sections it is from, each a
// link to its place in the note.
export default function AskAnswer({ ask, onOpen }) {
	if (ask.isPending) {
		return (
			<div className="vp-ask vp-ask--wait">
				<PvSpin /> Reading your notes…
			</div>
		);
	}
	if (ask.error) {
		return (
			<div className="vp-ask">
				<PvAlert type="error">
					{ask.error.response?.data?.error ?? "The question didn't get through"}
				</PvAlert>
			</div>
		);
	}
	const { answer, sources } = ask.data;
	return (
		<div className="vp-ask">
			<div className="vp-ask-answer">
				<ReactMarkdown remarkPlugins={[remarkGfm, remarkWikiLinksAsText]}>
					{answer}
				</ReactMarkdown>
			</div>
			{sources.length > 0 && (
				<>
					<div className="vp-search-group">From</div>
					{sources.map((s) => (
						<button
							key={s.n}
							type="button"
							className="vp-search-item"
							onClick={() => onOpen(s)}
						>
							<span className="vp-ask-n">{s.n}</span>
							<span className="vp-search-item-label">{s.heading}</span>
						</button>
					))}
				</>
			)}
		</div>
	);
}
