import { useEffect, useState } from "react";
import { PvIconButton } from "@/ui";
import { useSprite } from "../../../sprites";
import HomeToday from "./HomeToday";
import SpriteStage from "./SpriteStage";
import Starfield from "./Starfield";
import "./Home.css";

// Rotating quips — same set as the mobile empty state; reference the active
// mascot by name.
const makeQuips = (name) => [
	`Pick a note, or ${name} keeps floating...`,
	`Nothing selected. ${name} is judging you.`,
	`Empty. ${name} fetched a whole lot of nothing.`,
	`No note open — ${name}'s getting dizzy up here.`,
	`Go on, click something. ${name} dares you.`,
	`404: note not selected. ${name} shrugs.`,
];

export default function Home({ onBack }) {
	const { name } = useSprite();
	const [typed, setTyped] = useState("");

	// Terminal-style typewriter: type a quip out char by char, hold, backspace
	// it, then move to the next one. A single recursive timeout chain drives the
	// whole cycle so the speeds stay independent of React's render cadence.
	useEffect(() => {
		const QUIPS = makeQuips(name);
		const TYPE_MS = 55; // per character typed
		const DELETE_MS = 25; // per character erased
		const HOLD_MS = 2400; // pause on the full line
		const GAP_MS = 500; // pause on the empty line before the next quip
		let quipIndex = 0;
		let charIndex = 0;
		let deleting = false;
		let timeout;

		const tick = () => {
			const full = QUIPS[quipIndex];
			if (!deleting) {
				charIndex += 1;
				setTyped(full.slice(0, charIndex));
				if (charIndex >= full.length) {
					deleting = true;
					timeout = setTimeout(tick, HOLD_MS);
				} else {
					timeout = setTimeout(tick, TYPE_MS);
				}
			} else {
				charIndex -= 1;
				setTyped(full.slice(0, charIndex));
				if (charIndex <= 0) {
					deleting = false;
					quipIndex = (quipIndex + 1) % QUIPS.length;
					timeout = setTimeout(tick, GAP_MS);
				} else {
					timeout = setTimeout(tick, DELETE_MS);
				}
			}
		};

		timeout = setTimeout(tick, GAP_MS);
		return () => clearTimeout(timeout);
	}, [name]);

	return (
		<div className="piuma-home-container">
			<Starfield />

			{onBack ? (
				<PvIconButton
					size="lg"
					className="piuma-home-back"
					icon="☰"
					label="Back to notes list"
					onClick={onBack}
				/>
			) : null}
			<SpriteStage pixelSize={6} />
			<div className="piuma-home-text">
				<span className="piuma-home-typed">
					{typed}
					<span className="piuma-home-cursor" aria-hidden="true" />
				</span>
			</div>

			<HomeToday />
		</div>
	);
}
