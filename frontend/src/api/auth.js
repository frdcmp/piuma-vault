import axiosInstance from "./axiosInstance";

/**
 * Signing in is frdcmp's: the vault turns its session (a cookie the browser
 * sends with this same-origin call) into the vault's own tokens. 401: not
 * signed in to frdcmp (the body has `login_url`); 403: no vault for this
 * account. `_retry` keeps the 401 from going through the refresh-and-redirect
 * interceptor, which would send the login page to itself.
 */
export const postFrdcmpSession = async () => {
	const { data } = await axiosInstance.post(
		"/auth/frdcmp/session",
		{},
		{ _retry: true },
	);
	return data;
};

/** Where frdcmp's login is (coming back to `next`), and its sign-out. */
export const getFrdcmpLinks = async (next) => {
	const { data } = await axiosInstance.get("/auth/frdcmp", {
		params: { next },
		_retry: true,
	});
	return data;
};

export const postTokenRefresh = async ({ refresh_token }) => {
	const { data } = await axiosInstance.post("/auth/refresh", { refresh_token });
	return data;
};
