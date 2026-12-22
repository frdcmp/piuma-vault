import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
	createConversation,
	deleteConversation,
	fetchAgents,
	fetchAiStatus,
	fetchAllModels,
	fetchConversation,
	fetchConversations,
	fetchProfile,
	updateModel,
	updateProfile,
} from "../api/agentChatApi";

export const agentKeys = {
	all: ["agents"],
	agents: ["agents", "list"],
	ai: ["agents", "ai"],
	allModels: ["agents", "all-models"],
	profile: (agent) => ["agents", "profile", agent],
	conversations: (agent) => ["agents", "conversations", agent ?? null],
	conversation: (id) => ["agents", "conversation", id],
};

// ── Reads ────────────────────────────────────────────────────────────────────
export const useAgentList = (options = {}) =>
	useQuery({
		queryKey: agentKeys.agents,
		queryFn: fetchAgents,
		staleTime: 60_000,
		...options,
	});

/** Whether the person has an AI key ({ ok, jev, why }). */
export const useAiStatus = (options = {}) =>
	useQuery({
		queryKey: agentKeys.ai,
		queryFn: fetchAiStatus,
		staleTime: 60_000,
		...options,
	});

// The models of the person's AI key.
export const useAllModels = (options = {}) =>
	useQuery({
		queryKey: agentKeys.allModels,
		queryFn: fetchAllModels,
		staleTime: 60_000,
		...options,
	});

export const useAgentProfile = (agent, options = {}) =>
	useQuery({
		queryKey: agentKeys.profile(agent),
		queryFn: () => fetchProfile(agent),
		enabled: !!agent,
		...options,
	});

export const useConversations = (agent, options = {}) =>
	useQuery({
		queryKey: agentKeys.conversations(agent),
		queryFn: () => fetchConversations(agent),
		...options,
	});

export const useConversation = (id, options = {}) =>
	useQuery({
		queryKey: agentKeys.conversation(id),
		queryFn: () => fetchConversation(id),
		enabled: !!id,
		...options,
	});

// ── Mutations ────────────────────────────────────────────────────────────────
export const useUpdateModel = () => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: updateModel,
		onSuccess: () => qc.invalidateQueries({ queryKey: agentKeys.all }),
	});
};
export const useUpdateAgentProfile = () => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: updateProfile,
		onSuccess: (data) => {
			qc.invalidateQueries({ queryKey: agentKeys.profile(data?.agent) });
			// the profile of the user is the memory's first layer (its gauge)
			qc.invalidateQueries({ queryKey: ["memory"] });
		},
	});
};

export const useCreateConversation = () => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: createConversation,
		onSuccess: () =>
			qc.invalidateQueries({ queryKey: ["agents", "conversations"] }),
	});
};
export const useDeleteConversation = () => {
	const qc = useQueryClient();
	return useMutation({
		mutationFn: deleteConversation,
		onSuccess: () =>
			qc.invalidateQueries({ queryKey: ["agents", "conversations"] }),
	});
};
