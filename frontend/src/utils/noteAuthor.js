// Who made a note's change, from the source the backend records.
const LABELS = {
	user: "you",
	agent: "an AI agent",
	share: "a share link",
	recorder: "the recorder",
	pigeon: "Pigeon",
	restore: "a restore",
};

export const noteAuthor = (source) => LABELS[source] ?? null;
