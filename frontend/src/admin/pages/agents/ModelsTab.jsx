import {
	PvAlert,
	PvIconButton,
	PvInput,
	PvSpin,
	PvTable,
	pvMessage,
} from "@/ui";
import { useAiStatus, useAllModels, useUpdateModel } from "../../../queries";

export const errMsg = (e, fallback) =>
	e?.response?.data?.error || e?.message || fallback;

/** "$0.3", "$0.006"; "—" for nothing */
const usd = (n) => (n > 0 ? `$${Number(n.toFixed(4))}` : "—");

/**
 * The models on the person's AI key, which the admin of frdcmp gives: the starred one is what a new
 * chat starts on. What each can do is set here; its name and prices come with it.
 */
export default function ModelsTab() {
	const { data: ai, isLoading } = useAiStatus();
	const { data: models = [] } = useAllModels();
	const update = useUpdateModel();

	const save = (m, patch, done) =>
		update.mutate(
			{ id: m.id, ...patch },
			{
				onSuccess: () => done && pvMessage.success(done),
				onError: (e) => pvMessage.error(errMsg(e, "Couldn't save")),
			},
		);

	const columns = [
		{
			key: "default",
			title: "",
			width: 36,
			render: (_, m) => (
				<PvIconButton
					size="sm"
					variant="ghost"
					active={m.is_default}
					label={m.is_default ? "The default model" : "Make it the default"}
					icon={m.is_default ? "★" : "☆"}
					onClick={() =>
						!m.is_default &&
						save(
							m,
							{ is_default: true },
							`New chats start on ${m.display_name}`,
						)
					}
				/>
			),
		},
		{
			key: "name",
			title: "Model",
			sorter: (a, b) => a.display_name.localeCompare(b.display_name),
			render: (_, m) => (
				<div className="ag-mname">
					<strong>{m.display_name}</strong>
					<code>{m.model_id}</code>
				</div>
			),
		},
		{
			key: "caps",
			title: "Can",
			render: (_, m) => (
				<div className="ag-caps">
					{[
						["thinking", "supports_thinking", "var(--vp-violet)"],
						["vision", "supports_vision", "var(--vp-info)"],
						["tools", "supports_tools", "var(--vp-success)"],
					].map(([label, field, tone]) => (
						<Cap
							key={field}
							on={m[field]}
							label={label}
							tone={tone}
							onClick={() => save(m, { [field]: !m[field] })}
						/>
					))}
				</div>
			),
		},
		{
			key: "ctx",
			title: "Context, tokens",
			width: 140,
			render: (_, m) => (
				<PvInput
					key={m.context_window ?? "none"}
					type="number"
					min="1"
					defaultValue={m.context_window ?? ""}
					placeholder="its own"
					aria-label={`Context window of ${m.display_name}`}
					onBlur={(e) => {
						const n = Math.round(Number(e.target.value));
						if (n > 0 && n !== m.context_window)
							save(m, { context_window: n }, "Saved");
					}}
				/>
			),
		},
		{
			key: "price",
			title: "Price / 1M · in · cached · out",
			align: "right",
			render: (_, m) => (
				<span className="ag-price">
					{usd(m.price_input)} <span className="vp-muted">·</span>{" "}
					<span className="vp-muted">{usd(m.price_cached)}</span>{" "}
					<span className="vp-muted">·</span> {usd(m.price_output)}
				</span>
			),
		},
	];

	if (isLoading) return <PvSpin block label="Loading your models…" />;
	return (
		<div className="ag-models">
			{ai && !ai.ok ? (
				<PvAlert type="warning" title="No AI to work with">
					{ai.why}. Notes, search and the Inbox work without it.
				</PvAlert>
			) : null}
			<PvTable
				size="sm"
				minWidth={640}
				columns={columns}
				data={models}
				rowKey="id"
				emptyText="No models on your AI key."
			/>
		</div>
	);
}

/** A capability: lit when the model has it; a click switches it. */
function Cap({ on, label, tone, onClick }) {
	return (
		<button
			type="button"
			className="ag-cap"
			data-on={on ? "true" : undefined}
			style={on ? { "--ag-cap": tone } : undefined}
			title={
				on
					? `${label}: on (click to turn off)`
					: `${label}: off (click to turn on)`
			}
			onClick={(e) => {
				e.stopPropagation();
				onClick();
			}}
		>
			{label}
		</button>
	);
}
