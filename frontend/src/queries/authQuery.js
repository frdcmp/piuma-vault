import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { getFrdcmpLinks, postFrdcmpSession } from "../api/auth";

/** frdcmp's login (coming back to `next`) and sign-out links. */
export const useFrdcmpLinks = (next) => {
	return useQuery({
		queryKey: ["frdcmpLinks", next],
		queryFn: () => getFrdcmpLinks(next),
		staleTime: 60_000,
		retry: 1,
		refetchOnWindowFocus: false,
	});
};

/** The frdcmp session for the vault's tokens, kept as before. */
export const useFrdcmpSignIn = () => {
	const queryClient = useQueryClient();
	return useMutation({
		mutationFn: postFrdcmpSession,
		onSuccess: (data) => {
			if (!data?.access_token) return;
			localStorage.setItem("token", data.access_token);
			localStorage.setItem("refreshToken", data.refresh_token);
			queryClient.invalidateQueries({ queryKey: ["userMe"] });
		},
	});
};

/**
 * Signs out here and on frdcmp (every app of the suite at once), which then
 * shows its login page coming back to the vault.
 */
export const useLogout = () => {
	const queryClient = useQueryClient();
	return async () => {
		localStorage.removeItem("token");
		localStorage.removeItem("refreshToken");
		queryClient.setQueryData(["userMe"], null);
		queryClient.invalidateQueries({ queryKey: ["userMe"] });
		try {
			const { logout_url } = await getFrdcmpLinks("/");
			window.location.href = logout_url;
		} catch {
			window.location.href = `${import.meta.env.BASE_URL}settings/login`;
		}
	};
};
