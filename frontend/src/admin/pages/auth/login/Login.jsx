import { useEffect, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { LockGlyph, PvAlert, PvButton } from "@/ui";
import PixelLoader from "../../../../components/PixelLoader";
import { useFrdcmpLinks, useFrdcmpSignIn } from "../../../../queries";
import Starfield from "../../../components/notes/Starfield";
import "../auth-chrome.css";

/**
 * Signing in is frdcmp's. On arrival (and on coming back from frdcmp's login
 * page, at /auth/frdcmp?next=…) the vault asks for its tokens with the frdcmp
 * session the browser already has; without one the page offers frdcmp's login,
 * which comes back here. Someone frdcmp knows but who has no vault is told so.
 */
const Login = () => {
	const navigate = useNavigate();
	const [searchParams] = useSearchParams();
	const signIn = useFrdcmpSignIn();
	const tried = useRef(false);
	const [landing, setLanding] = useState(false);

	let redirectTo =
		searchParams.get("next") || searchParams.get("redirectTo") || "/";
	const basename = import.meta.env.BASE_URL || "/";
	if (redirectTo.startsWith(basename) && basename !== "/") {
		redirectTo = redirectTo.replace(basename, "/");
	}
	if (!redirectTo.startsWith("/") || redirectTo.startsWith("//")) {
		redirectTo = "/";
	}
	const links = useFrdcmpLinks(redirectTo);

	useEffect(() => {
		if (tried.current) return;
		tried.current = true;
		signIn.mutate(undefined, {
			onSuccess: (data) => {
				if (!data?.access_token) return;
				// the pixel loader briefly, so entering feels like a transition
				setLanding(true);
				setTimeout(() => navigate(redirectTo), 1200);
			},
		});
	}, [signIn, navigate, redirectTo]);

	if (landing) {
		return <PixelLoader message="Entering vault" />;
	}

	const status = signIn.error?.response?.status;
	const message = signIn.error?.response?.data?.error;
	const checking = signIn.isPending || (!signIn.isError && !signIn.isSuccess);
	const noVault = status === 403;
	const unreachable = signIn.isError && status !== 401 && status !== 403;

	let panelTitle = "auth — frdcmp";
	if (noVault) panelTitle = "auth — no vault";

	return (
		<div className="vault-pixel vp-scanlines vp-auth-layout vp-auth-immersive">
			<Starfield />

			<div className="vp-auth-stack">
				<div className="vp-auth-brand">
					<LockGlyph open={false} />
					<div className="vp-auth-brand-text">
						<span className="vp-auth-brand-name">PIUMA VAULT</span>
						<span className="vp-auth-brand-tag">secure access</span>
					</div>
				</div>

				<section className="vp-panel vp-auth-panel">
					<header className="vp-panel-bar">
						<span className="vp-dots">
							<span />
							<span />
							<span />
						</span>
						<h3 className="vp-panel-title">{panelTitle}</h3>
						<span className="vp-auth-led" aria-hidden="true" />
					</header>
					<div className="vp-panel-body">
						{checking && (
							<p className="vp-text vp-muted vp-auth-boot">
								Checking your frdcmp sign-in
								<span className="vp-auth-caret" />
							</p>
						)}

						{!checking && noVault && (
							<>
								<h2 className="vp-h2 vp-auth-title">No vault for you yet</h2>
								<p className="vp-text vp-muted vp-auth-subtitle">
									You're signed in to frdcmp, but this account doesn't have a
									Piuma Vault. Ask an admin for one.
								</p>
								{links.data?.logout_url && (
									<PvButton block href={links.data.logout_url}>
										Use another account
									</PvButton>
								)}
							</>
						)}

						{!checking && !noVault && (
							<>
								<h2 className="vp-h2 vp-auth-title">Sign in</h2>
								<p className="vp-text vp-muted vp-auth-subtitle">
									Your vault opens with your frdcmp account.
								</p>

								{unreachable && (
									<PvAlert
										type="error"
										title="Can't sign in right now"
										className="vp-auth-alert"
									>
										{message ||
											"frdcmp can't be reached. Try again in a minute."}
									</PvAlert>
								)}

								<PvButton
									variant="primary"
									block
									href={links.data?.login_url}
									disabled={!links.data?.login_url}
								>
									Sign in with frdcmp
								</PvButton>
							</>
						)}
					</div>
				</section>

				<p className="vp-auth-foot">signed in through frdcmp · piuma vault</p>
			</div>
		</div>
	);
};

export default Login;
