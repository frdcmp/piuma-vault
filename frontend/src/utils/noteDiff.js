import { diffLines, diffWordsWithSpace } from "diff";

// Lines the same shown around a change; more of them are only counted.
const AROUND = 2;

const linesOf = (value) => value.replace(/\n$/, "").split("\n");

// What changed between two texts, by line, with the words that changed marked:
// `[{ key, type: "add" | "del" | "same", parts: [{ key, text, changed }] }]`,
// and `{ key, skipped }` where that many lines are the same. Empty: no change.
export function diffNote(before, after) {
	if (before === after) return [];
	const end = (t) => (t.endsWith("\n") ? t : `${t}\n`);
	const blocks = diffLines(end(before), end(after));
	const rows = [];
	const push = (type, parts) =>
		rows.push({
			key: rows.length,
			type,
			parts: parts.map((p, i) => ({ key: i, ...p })),
		});

	for (let i = 0; i < blocks.length; i++) {
		const b = blocks[i];
		const next = blocks[i + 1];
		if (b.removed && next?.added) {
			const old = linesOf(b.value);
			const now = linesOf(next.value);
			const pairs = old.length === now.length;
			const words = pairs
				? old.map((line, n) => diffWordsWithSpace(line, now[n]))
				: null;
			old.forEach((text, n) => {
				push(
					"del",
					words
						? words[n]
								.filter((p) => !p.added)
								.map((p) => ({ text: p.value, changed: p.removed }))
						: [{ text }],
				);
			});
			now.forEach((text, n) => {
				push(
					"add",
					words
						? words[n]
								.filter((p) => !p.removed)
								.map((p) => ({ text: p.value, changed: p.added }))
						: [{ text }],
				);
			});
			i += 1;
		} else if (b.added || b.removed) {
			for (const text of linesOf(b.value)) {
				push(b.added ? "add" : "del", [{ text }]);
			}
		} else {
			const lines = linesOf(b.value);
			const head = i === 0 ? 0 : AROUND;
			const tail = i === blocks.length - 1 ? 0 : AROUND;
			const hidden = lines.length - head - tail;
			lines.forEach((text, n) => {
				if (hidden > 1 && n >= head && n < head + hidden) {
					if (n === head) rows.push({ key: rows.length, skipped: hidden });
				} else push("same", [{ text }]);
			});
		}
	}
	return rows;
}
