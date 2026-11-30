import {
	AudioOutlined,
	BarChartOutlined,
	CameraOutlined,
	EnvironmentOutlined,
	ExportOutlined,
	FileOutlined,
	PlaySquareOutlined,
	SmileOutlined,
	StarOutlined,
	UserOutlined,
	VideoCameraOutlined,
} from "@ant-design/icons";

// The icon of what a message carries, by the name chatText's labelOf and
// previewOf give it ("camera", "mic", "pin"…); a name it doesn't know: a file.
const ICONS = {
	camera: CameraOutlined,
	video: VideoCameraOutlined,
	reel: PlaySquareOutlined,
	mic: AudioOutlined,
	sticker: SmileOutlined,
	file: FileOutlined,
	person: UserOutlined,
	pin: EnvironmentOutlined,
	poll: BarChartOutlined,
	open: ExportOutlined,
	sparkle: StarOutlined,
};

export default function LabelIcon({ name, className }) {
	const Icon = ICONS[name] ?? FileOutlined;
	return <Icon className={className} aria-hidden />;
}
