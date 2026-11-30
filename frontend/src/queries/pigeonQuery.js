import {
	useInfiniteQuery,
	useMutation,
	useQuery,
	useQueryClient,
} from "@tanstack/react-query";
import {
	composePigeonReply,
	deletePigeonAccessGroup,
	deletePigeonFact,
	deletePigeonRule,
	disconnectPigeon,
	downloadPigeonMedia,
	endPigeonAway,
	fetchPigeonAccess,
	fetchPigeonAccessGroup,
	fetchPigeonAway,
	fetchPigeonChats,
	fetchPigeonConnections,
	fetchPigeonConnectLink,
	fetchPigeonContact,
	fetchPigeonContactAccess,
	fetchPigeonContacts,
	fetchPigeonConversation,
	fetchPigeonConversationAccess,
	fetchPigeonFacts,
	fetchPigeonGeneral,
	fetchPigeonGroupSuggestion,
	fetchPigeonItemHtml,
	fetchPigeonItems,
	fetchPigeonNoteAccess,
	fetchPigeonPairing,
	fetchPigeonPersonChat,
	fetchPigeonPersonItems,
	fetchPigeonRuleRuns,
	fetchPigeonRules,
	fetchPigeonSettings,
	fetchPigeonUses,
	grantPigeonAccess,
	importPigeonWhatsappNames,
	judgePigeonFact,
	learnAllPigeonContacts,
	markPigeonPersonRead,
	markPigeonRead,
	markPigeonReplyWrong,
	mergePigeonContacts,
	pausePigeonSharing,
	pigeonEmailAction,
	pressPigeonCard,
	reactToPigeonItem,
	resumePigeonAuto,
	resumePigeonPersonAuto,
	resumePigeonSharing,
	revokePigeonAccess,
	savePigeonAccessGroup,
	sendPigeonFile,
	sendPigeonMessage,
	setPigeonAway,
	setPigeonContact,
	setPigeonContactNote,
	setPigeonContactSwitches,
	setPigeonConversationInstructions,
	setPigeonConversationSwitches,
	setPigeonRule,
	setPigeonSettings,
	takePigeonComposed,
	tryPigeonAccess,
	tryPigeonRule,
} from "../api/pigeon";
import usePigeonWorkingStore from "../store/pigeonWorkingStore";
import { useResourceLiveUpdates } from "./liveUpdates";

// The chat list and a chat's messages come a page at a time.
const LIST_PAGE = 50;
const ITEMS_PAGE = 50;

export const pigeonKeys = {
	all: ["pigeon"],
	lists: () => ["pigeon", "conversations"],
	list: (params) => ["pigeon", "conversations", params ?? {}],
	conversation: (id) => ["pigeon", "conversation", id],
	items: (id) => ["pigeon", "items", id],
	general: () => ["pigeon", "general"],
	contacts: (q) => ["pigeon", "contacts", q ?? ""],
	contact: (id) => ["pigeon", "contact", id],
	rules: () => ["pigeon", "rules"],
	ruleRuns: (id) => ["pigeon", "rule-runs", id],
	settings: () => ["pigeon", "settings"],
	away: () => ["pigeon", "away"],
	access: () => ["pigeon", "access"],
	contactAccess: (id) => ["pigeon", "access", "contact", id],
	noteAccess: (target) => ["pigeon", "access", "notes", target ?? {}],
	connections: () => ["pigeon", "connections"],
	composed: (id) => ["pigeon", "composed", id],
	conversationAccess: (id) => ["pigeon", "access", "conversation", id],
	pairing: (connector) => ["pigeon", "pairing", connector],
	chats: (params) => ["pigeon", "chats", params ?? {}],
	person: (id) => ["pigeon", "person", id],
	personItems: (id, connector, conversation) => [
		"pigeon",
		"person-items",
		id,
		connector ?? "",
		conversation ?? "",
	],
};

// Everything a chat shows, by person or by thread: refreshed whenever any thread changes.
const invalidateChats = (qc) => {
	qc.invalidateQueries({ queryKey: ["pigeon", "chats"] });
	qc.invalidateQueries({ queryKey: ["pigeon", "person"] });
	qc.invalidateQueries({ queryKey: ["pigeon", "person-items"] });
};

// ── Live updates ────────────────────────────────────────────────────────────
//
// The backend streams `{kind, id}`; everything is re-fetched through the
// normal routes. A conversation event refreshes that chat and the list.
const applyPigeonEvent = (qc, kind, id, data) => {
	const inv = (queryKey) => qc.invalidateQueries({ queryKey });
	// a step of Pigeon's, a push: nothing in a chat changed
	const quiet = [
		"message_in",
		"connections",
		"pigeon_working",
		"pigeon_composed",
	];
	if (!quiet.includes(kind)) invalidateChats(qc);
	switch (kind) {
		case "conversation":
			inv(pigeonKeys.lists());
			if (id) {
				inv(pigeonKeys.conversation(id));
				inv(pigeonKeys.items(id));
			}
			return;
		case "conversations":
			inv(pigeonKeys.lists());
			inv(["pigeon", "contacts"]);
			inv(["pigeon", "contact"]);
			return;
		case "news":
			inv(pigeonKeys.general());
			inv(pigeonKeys.lists());
			return;
		case "settings":
			inv(pigeonKeys.settings());
			inv(pigeonKeys.away());
			inv(["pigeon", "conversation"]);
			inv(["pigeon", "contacts"]);
			return;
		case "connections":
			inv(pigeonKeys.settings());
			inv(pigeonKeys.connections());
			return;
		case "access":
			// who may be told what, the pause, what Pigeon knows: the chats were
			// refreshed above (a reply's "this was wrong")
			inv(pigeonKeys.access());
			return;
		case "message_in":
			// the phone's push; the conversation event refreshes the chat
			return;
		case "pigeon_working":
			// where Pigeon is with a chat's newest messages: the chat's line
			if (id) usePigeonWorkingStore.getState().note(id, data);
			return;
		case "pigeon_composed":
			// the words Pigeon wrote for a chat's message box are ready: the chat
			// open on that thread takes them (usePigeonComposedReady)
			if (id) qc.setQueryData(pigeonKeys.composed(id), Date.now());
			return;
		default:
			inv(pigeonKeys.all);
	}
};

export function usePigeonLiveUpdates() {
	useResourceLiveUpdates({
		path: "/admin/pigeon/events",
		event: "pigeon",
		queryKey: pigeonKeys.all,
		onEvent: applyPigeonEvent,
	});
}

// ── Chats ───────────────────────────────────────────────────────────────────

export function usePigeonConversation(id) {
	return useQuery({
		queryKey: pigeonKeys.conversation(id),
		queryFn: () => fetchPigeonConversation(id),
		enabled: !!id,
	});
}

// Pages run newest → older; `select` gives the messages and news oldest first.
export function usePigeonItems(id) {
	return useInfiniteQuery({
		queryKey: pigeonKeys.items(id),
		queryFn: ({ pageParam }) =>
			fetchPigeonItems({
				id,
				before: pageParam ?? undefined,
				limit: ITEMS_PAGE,
			}),
		initialPageParam: null,
		getNextPageParam: (last) => (last?.more ? last.items?.[0]?.at : undefined),
		enabled: !!id,
		select: (data) => {
			const pages = [...data.pages].reverse();
			return {
				items: pages.flatMap((p) => p.items ?? []),
				news: pages.flatMap((p) => p.news ?? []),
				// who wrote them: handle → { name, slug }
				senders: Object.assign({}, ...pages.map((p) => p.senders ?? {})),
			};
		},
	});
}

// An email as it was sent, while it's open.
export function usePigeonItemHtml(id) {
	return useQuery({
		queryKey: ["pigeon", "item-html", id],
		queryFn: () => fetchPigeonItemHtml(id),
		enabled: !!id,
		staleTime: 60 * 60 * 1000,
	});
}

export function usePigeonGeneral() {
	return useQuery({
		queryKey: pigeonKeys.general(),
		queryFn: fetchPigeonGeneral,
	});
}

const useChatMutation = (fn) => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: fn,
		onSuccess: (_d, vars) => {
			const id = typeof vars === "object" ? vars?.id : vars;
			invalidateChats(qc);
			qc.invalidateQueries({ queryKey: pigeonKeys.lists() });
			if (id) {
				qc.invalidateQueries({ queryKey: pigeonKeys.conversation(id) });
				qc.invalidateQueries({ queryKey: pigeonKeys.items(id) });
			}
		},
	});
};

// A send's `replyTo`: the message it answers, where the channel has that.
export const useSendPigeonMessage = () => useChatMutation(sendPigeonMessage);
export const useSendPigeonFile = () => useChatMutation(sendPigeonFile);
export const useResumePigeonAuto = () => useChatMutation(resumePigeonAuto);
// A message's file saved on this computer.
export const useDownloadPigeonMedia = () =>
	useMutation({ mutationFn: downloadPigeonMedia });

// Pigeon's words for your box; nothing changes on the vault. The asking is
// answered at once ({ writing }); the words are taken when they're there.
export const useComposePigeonReply = () =>
	useMutation({ mutationFn: composePigeonReply });
export const useTakePigeonComposed = () =>
	useMutation({ mutationFn: takePigeonComposed });
// When the live stream last said a thread's words for the box are ready.
export const usePigeonComposedReady = (id) =>
	useQuery({
		queryKey: pigeonKeys.composed(id),
		queryFn: () => Date.now(),
		enabled: false,
	}).data;

// Your emoji on a message (`{ item, emoji }`, "" takes it off): shown on it at
// once, the chat refetched after.
export function useReactPigeonItem() {
	const qc = useQueryClient();
	const chats = [
		["pigeon", "items"],
		["pigeon", "person-items"],
	];
	return useMutation({
		mutationFn: reactToPigeonItem,
		onMutate: ({ item, emoji }) => {
			const mark = (i) => {
				if (i.id !== item) return i;
				const { me: _, ...theirs } = i.reactions ?? {};
				return {
					...i,
					reactions: emoji ? { ...theirs, me: { emoji, me: true } } : theirs,
				};
			};
			for (const queryKey of chats)
				qc.setQueriesData({ queryKey }, (d) =>
					d?.pages
						? {
								...d,
								pages: d.pages.map((p) =>
									p?.items ? { ...p, items: p.items.map(mark) } : p,
								),
							}
						: d,
				);
		},
		onSettled: () =>
			Promise.all(chats.map((queryKey) => qc.invalidateQueries({ queryKey }))),
	});
}

// A chat's access and your instructions for Pigeon in it (a group chat's).
export const usePigeonConversationAccess = (id, enabled = true) =>
	useQuery({
		queryKey: pigeonKeys.conversationAccess(id),
		queryFn: () => fetchPigeonConversationAccess(id),
		enabled: !!id && enabled,
	});
export function useSetPigeonConversationInstructions() {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: setPigeonConversationInstructions,
		onSuccess: (_d, { id }) =>
			qc.invalidateQueries({ queryKey: pigeonKeys.conversationAccess(id) }),
	});
}
export const useSetPigeonConversationSwitches = () =>
	useChatMutation(setPigeonConversationSwitches);

// Away mode: whether you're away; going away, or back.
export const usePigeonAway = () =>
	useQuery({ queryKey: pigeonKeys.away(), queryFn: fetchPigeonAway });
const useAwayMutation = (fn) => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: fn,
		onSuccess: (data) => {
			qc.setQueryData(pigeonKeys.away(), { away: data?.away ?? null });
			return qc.invalidateQueries({ queryKey: pigeonKeys.general() });
		},
	});
};
export const useSetPigeonAway = () => useAwayMutation(setPigeonAway);
export const useEndPigeonAway = () => useAwayMutation(endPigeonAway);

// What Pigeon may tell people: the catalogue, the pause, who holds what.
export const usePigeonAccess = (enabled = true) =>
	useQuery({
		queryKey: pigeonKeys.access(),
		queryFn: fetchPigeonAccess,
		enabled,
	});
const useSharingMutation = (fn) => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: fn,
		onSuccess: () => qc.invalidateQueries({ queryKey: pigeonKeys.access() }),
	});
};
export const usePausePigeonSharing = () =>
	useSharingMutation(pausePigeonSharing);
export const useResumePigeonSharing = () =>
	useSharingMutation(resumePigeonSharing);

// What a person holds, and who may be told from a note or a folder
// (target: { noteId } | { folder }).
export const usePigeonContactAccess = (id) =>
	useQuery({
		queryKey: pigeonKeys.contactAccess(id),
		queryFn: () => fetchPigeonContactAccess(id),
		enabled: !!id,
	});
export const usePigeonNoteAccess = (target) =>
	useQuery({
		queryKey: pigeonKeys.noteAccess(target),
		queryFn: () => fetchPigeonNoteAccess(target),
		enabled: !!(target?.noteId || target?.folder),
	});
export const useGrantPigeonAccess = () => useSharingMutation(grantPigeonAccess);
export const useRevokePigeonAccess = () =>
	useSharingMutation(revokePigeonAccess);

// access: groups, what Pigeon knows about you, what was told, a permission
// tried. Under the access key: any change to who holds what refreshes them.
const accessKey = (...k) => [...pigeonKeys.access(), ...k];
export const usePigeonAccessGroup = (id) =>
	useQuery({
		queryKey: accessKey("group", id),
		queryFn: () => fetchPigeonAccessGroup(id),
		enabled: !!id,
	});
export const useSavePigeonAccessGroup = () =>
	useSharingMutation(savePigeonAccessGroup);
export const useDeletePigeonAccessGroup = () =>
	useSharingMutation(deletePigeonAccessGroup);
// The group Jev would put a person in (asked while `on`): { group_id, group, p } | null.
export const usePigeonGroupSuggestion = (id, on = true) =>
	useQuery({
		queryKey: accessKey("suggest", id),
		queryFn: () => fetchPigeonGroupSuggestion(id),
		enabled: !!id && on,
		select: (d) => d?.suggestion ?? null,
		staleTime: 10 * 60 * 1000,
		retry: false,
	});
export const usePigeonFacts = () =>
	useQuery({
		queryKey: accessKey("facts"),
		queryFn: fetchPigeonFacts,
		select: (d) => d?.facts ?? [],
	});
export const useDeletePigeonFact = () => useSharingMutation(deletePigeonFact);
export const usePigeonUses = (params) =>
	useQuery({
		queryKey: accessKey("uses", params ?? {}),
		queryFn: () => fetchPigeonUses(params),
		select: (d) => d?.uses ?? [],
	});
export const useTryPigeonAccess = () =>
	useMutation({ mutationFn: tryPigeonAccess });

// "This was wrong" on a reply of Pigeon's: the messages again (its mark), and
// who holds what (the permissions behind it went back to Ask).
export function useMarkPigeonReplyWrong() {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: markPigeonReplyWrong,
		onSuccess: () =>
			Promise.all(
				[
					["pigeon", "items"],
					["pigeon", "person-items"],
					pigeonKeys.access(),
				].map((queryKey) => qc.invalidateQueries({ queryKey })),
			),
	});
}

// Archive or trash an email: the chats' messages and the lists again.
export function usePigeonEmailAction() {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: pigeonEmailAction,
		onSuccess: () =>
			Promise.all(
				[
					["pigeon", "items"],
					["pigeon", "person-items"],
					pigeonKeys.lists(),
					["pigeon", "chats"],
				].map((queryKey) => qc.invalidateQueries({ queryKey })),
			),
	});
}

export function useMarkPigeonRead() {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: markPigeonRead,
		onSuccess: () => qc.invalidateQueries({ queryKey: pigeonKeys.lists() }),
	});
}

// A card's button. `conversationId` (null for a card of no chat) says which chat
// to refresh; Pigeon's own chat shows every chat's cards, so it always is.
// Settled, not only succeeded: a card already decided elsewhere ("not pending")
// leaves too.
export function usePressPigeonCard() {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: ({ conversationId: _c, ...card }) => pressPigeonCard(card),
		onSettled: (_d, _e, { conversationId }) => {
			invalidateChats(qc);
			qc.invalidateQueries({ queryKey: pigeonKeys.lists() });
			qc.invalidateQueries({ queryKey: pigeonKeys.general() });
			if (conversationId) {
				qc.invalidateQueries({
					queryKey: pigeonKeys.conversation(conversationId),
				});
				qc.invalidateQueries({ queryKey: pigeonKeys.items(conversationId) });
			}
		},
	});
}

// ── Chats by person ─────────────────────────────────────────────────────────

// params: { filter?: "needs", connector?, q? }
export function usePigeonChats(params = {}) {
	return useInfiniteQuery({
		queryKey: pigeonKeys.chats(params),
		queryFn: ({ pageParam }) =>
			fetchPigeonChats({
				...params,
				before: pageParam ?? undefined,
				limit: LIST_PAGE,
			}),
		initialPageParam: null,
		getNextPageParam: (last) => {
			const rows = last?.chats ?? [];
			return rows.length === LIST_PAGE ? rows.at(-1)?.last_item_at : undefined;
		},
		select: (data) => data.pages.flatMap((p) => p.chats ?? []),
	});
}

export function usePigeonPersonChat(id) {
	return useQuery({
		queryKey: pigeonKeys.person(id),
		queryFn: () => fetchPigeonPersonChat(id),
		enabled: !!id,
	});
}

// A person's messages (one channel's when `connector` is set, one account's
// when `conversation` is), oldest first.
export function usePigeonPersonItems(id, connector, conversation) {
	return useInfiniteQuery({
		queryKey: pigeonKeys.personItems(id, connector, conversation),
		queryFn: ({ pageParam }) =>
			fetchPigeonPersonItems({
				id,
				connector: connector || undefined,
				conversation: conversation || undefined,
				before: pageParam ?? undefined,
				limit: ITEMS_PAGE,
			}),
		initialPageParam: null,
		getNextPageParam: (last) => (last?.more ? last.items?.[0]?.at : undefined),
		enabled: !!id,
		select: (data) => {
			const pages = [...data.pages].reverse();
			return {
				items: pages.flatMap((p) => p.items ?? []),
				news: pages.flatMap((p) => p.news ?? []),
				senders: Object.assign({}, ...pages.map((p) => p.senders ?? {})),
			};
		},
	});
}

const usePersonMutation = (fn) => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: fn,
		onSuccess: () => {
			invalidateChats(qc);
			qc.invalidateQueries({ queryKey: pigeonKeys.lists() });
		},
	});
};

export const useMarkPigeonPersonRead = () =>
	usePersonMutation(markPigeonPersonRead);
export const useResumePigeonPersonAuto = () =>
	usePersonMutation(resumePigeonPersonAuto);

// ── People ──────────────────────────────────────────────────────────────────

export function usePigeonContacts(q) {
	return useQuery({
		queryKey: pigeonKeys.contacts(q),
		queryFn: () => fetchPigeonContacts({ q: q || undefined, limit: 500 }),
		select: (d) => d?.contacts ?? [],
	});
}

export function usePigeonContact(id) {
	return useQuery({
		queryKey: pigeonKeys.contact(id),
		queryFn: () => fetchPigeonContact(id),
		enabled: !!id,
	});
}

const usePeopleMutation = (fn) => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: fn,
		onSuccess: () => {
			invalidateChats(qc);
			qc.invalidateQueries({ queryKey: ["pigeon", "contacts"] });
			qc.invalidateQueries({ queryKey: ["pigeon", "contact"] });
			qc.invalidateQueries({ queryKey: ["pigeon", "conversation"] });
			qc.invalidateQueries({ queryKey: pigeonKeys.lists() });
		},
	});
};

export const useSetPigeonContact = () => usePeopleMutation(setPigeonContact);
export const useSetPigeonContactNote = () =>
	usePeopleMutation(setPigeonContactNote);
export const useMergePigeonContacts = () =>
	usePeopleMutation(mergePigeonContacts);
export const useSetPigeonContactSwitches = () =>
	usePeopleMutation(setPigeonContactSwitches);
export const useJudgePigeonFact = () => usePeopleMutation(judgePigeonFact);
export const useImportPigeonWhatsappNames = () =>
	usePeopleMutation(importPigeonWhatsappNames);
export const useLearnAllPigeonContacts = () =>
	useMutation({ mutationFn: learnAllPigeonContacts });

// ── Rules ───────────────────────────────────────────────────────────────────

export function usePigeonRules() {
	return useQuery({
		queryKey: pigeonKeys.rules(),
		queryFn: fetchPigeonRules,
		select: (d) => d?.rules ?? [],
	});
}

export function usePigeonRuleRuns(id) {
	return useQuery({
		queryKey: pigeonKeys.ruleRuns(id),
		queryFn: () => fetchPigeonRuleRuns(id),
		enabled: id != null,
		select: (d) => d?.runs ?? [],
	});
}

const useRuleMutation = (fn) => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: fn,
		onSuccess: () => {
			qc.invalidateQueries({ queryKey: pigeonKeys.rules() });
			qc.invalidateQueries({ queryKey: ["pigeon", "rule-runs"] });
		},
	});
};

export const useSetPigeonRule = () => useRuleMutation(setPigeonRule);
export const useDeletePigeonRule = () => useRuleMutation(deletePigeonRule);
export const useTryPigeonRule = () => useRuleMutation(tryPigeonRule);

// ── Settings and connections ────────────────────────────────────────────────

export function usePigeonSettings() {
	return useQuery({
		queryKey: pigeonKeys.settings(),
		queryFn: fetchPigeonSettings,
	});
}

export function useSetPigeonSettings() {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: setPigeonSettings,
		onSuccess: () => {
			qc.invalidateQueries({ queryKey: pigeonKeys.settings() });
			qc.invalidateQueries({ queryKey: ["pigeon", "conversation"] });
		},
	});
}

export function usePigeonConnections() {
	return useQuery({
		queryKey: pigeonKeys.connections(),
		queryFn: fetchPigeonConnections,
		select: (d) => d?.connections ?? [],
	});
}

export function useDisconnectPigeon() {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: disconnectPigeon,
		onSuccess: () => {
			qc.invalidateQueries({ queryKey: pigeonKeys.connections() });
			qc.invalidateQueries({ queryKey: pigeonKeys.settings() });
		},
	});
}

export const usePigeonConnectLink = () =>
	useMutation({ mutationFn: fetchPigeonConnectLink });

// WhatsApp's QR, polled while the pairing dialog is open (the code turns over).
export function usePigeonPairing(connector, open) {
	const qc = useQueryClient();
	return useQuery({
		queryKey: pigeonKeys.pairing(connector),
		queryFn: async () => {
			const p = await fetchPigeonPairing(connector);
			if (p?.state === "connected") {
				qc.invalidateQueries({ queryKey: pigeonKeys.connections() });
				qc.invalidateQueries({ queryKey: pigeonKeys.settings() });
			}
			return p;
		},
		enabled: !!connector && !!open,
		refetchInterval: (q) =>
			q.state.data?.state === "connected" ? false : 3000,
		staleTime: 0,
		gcTime: 0,
	});
}
