import { SearchOutlined, SettingOutlined } from "@ant-design/icons";
import { Link } from "react-router-dom";
import { PvIconButton } from "@/ui";
import { Sprite, useSprite } from "../../sprites";
import useSearchStore from "../../store/searchStore";
import { VoiceIndicator } from "../../voice/VoiceProvider";
import NavMenu from "../NavMenu/NavMenu";
import NotificationBell from "../NotificationBell";
import UserMenu from "../UserMenu";
import "../../admin/components/layout/layout.css";
import "./WorkspaceHeader.css";

// Slim top bar for the standalone workspace pages (Notes, Tasks, Calendar,
// Storage) — deliberately NOT the admin Header. Just the brand, the cross-app
// NavMenu, a settings shortcut, and the user menu.
export default function WorkspaceHeader() {
	const { sprite } = useSprite();
	const showSearch = useSearchStore((s) => s.show);

	return (
		<header className="ws-header">
			<Link to="/notes" className="ws-header-brand" aria-label="Home">
				<span className="ws-header-logo" role="img" aria-label="Piuma">
					<Sprite rows={sprite} pixelSize={2} />
				</span>
				<span className="ws-header-wordmark">vault</span>
			</Link>

			<NavMenu className="ws-header-nav" />

			<div className="ws-header-actions">
				<VoiceIndicator />
				<PvIconButton
					icon={<SearchOutlined />}
					label="Search (Ctrl+K)"
					onClick={showSearch}
				/>
				<PvIconButton to="/settings" icon={<SettingOutlined />} label="Admin" />
				<NotificationBell />
				<UserMenu size={30} />
			</div>
		</header>
	);
}
