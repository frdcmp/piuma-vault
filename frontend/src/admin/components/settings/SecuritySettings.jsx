import { PvPanel } from "@/ui";
import ScreenLockSettings from "./ScreenLockSettings";
import "./settings.css";

// Security settings tab. Signing in (password, email codes, two-step codes,
// devices) is frdcmp's account page; the vault keeps its own screen lock.
const SecuritySettings = () => {
	return (
		<div className="vp-stack">
			<PvPanel title="Signing in">
				<p className="vp-text">
					Your vault opens with your frdcmp account: its password, email codes
					and two-step verification are set on your frdcmp account page, and
					signing out of frdcmp signs you out here too.
				</p>
			</PvPanel>

			<ScreenLockSettings />
		</div>
	);
};

export default SecuritySettings;
