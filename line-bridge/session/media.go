package session

import (
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"mime"
	"strconv"
	"strings"

	"golang.org/x/crypto/hkdf"

	"github.com/beeper/line/pkg/line"
)

// File is a photo, video, voice message or file on a message: what it is, and where LINE keeps
// it (its object storage, "OBS"), so Download can fetch it later. Keys open a sealed one: they
// travel with the message, as WhatsApp's media key does.
type File struct {
	Kind    string `json:"kind"` // image, video, voice, document
	Mime    string `json:"mime,omitempty"`
	Name    string `json:"name,omitempty"`
	Size    int64  `json:"size,omitempty"`
	Seconds int    `json:"seconds,omitempty"`
	Width   int    `json:"width,omitempty"`
	Height  int    `json:"height,omitempty"`

	OID       string   `json:"oid,omitempty"`
	SID       string   `json:"sid,omitempty"`        // emi, emv, ema, emf (sealed) or m (plain)
	MessageID string   `json:"message_id,omitempty"` // the message's id, for a sealed one
	Public    string   `json:"public,omitempty"`     // a public resource's path (DOWNLOAD_URL)
	TID       string   `json:"tid,omitempty"`
	OBSPop    string   `json:"obs_pop,omitempty"`
	Keys      []string `json:"keys,omitempty"`
}

// ErrGone: LINE no longer keeps the file.
var ErrGone = errors.New("LINE no longer has this file")

// contentOf is what a message other than text holds: the handlers' Convert* in beeper/line's
// connector (image.go, video.go, audio.go, file.go, sticker.go, location.go, contact.go, call.go).
func contentOf(msg *line.Message, body string) ([]string, []File) {
	meta := msg.ContentMetadata
	switch msg.ContentType {
	case ContentImage, ContentVideo, ContentAudio, ContentFile:
		f, ok := fileOf(msg, body)
		if !ok {
			return []string{labelOf(msg.ContentType, "")}, nil
		}
		return nil, []File{f}
	case ContentSticker:
		return []string{"sticker"}, nil
	case ContentLocation:
		if loc := locationOf(msg, body); loc != "" {
			return []string{loc}, nil
		}
		return []string{"location"}, nil
	case ContentContact:
		if name := meta["displayName"]; name != "" {
			return []string{"contact: " + name}, nil
		}
		return []string{"contact"}, nil
	case ContentCall:
		return []string{callOf(meta)}, nil
	}
	return []string{fmt.Sprintf("LINE message of type %d", msg.ContentType)}, nil
}

// richText is the words of a message LINE draws itself, as beeper/line's connector reads them
// (handlers/flex.go): a Flex card's texts and buttons, each with its link; else, for one Pigeon
// has nothing better for, the preview LINE sends with it (ALT_TEXT). "" for the kinds contentOf takes.
func richText(msg *line.Message) string {
	switch msg.ContentType {
	case ContentImage, ContentVideo, ContentAudio, ContentFile, ContentSticker, ContentLocation, ContentContact, ContentCall:
		return ""
	case ContentFlex:
		var root flexPart
		if json.Unmarshal([]byte(msg.ContentMetadata["FLEX_JSON"]), &root) == nil {
			if lines := root.lines(nil); len(lines) > 0 {
				return strings.Join(lines, "\n")
			}
		}
	}
	return strings.TrimSpace(msg.ContentMetadata["ALT_TEXT"])
}

// flexPart is one box, text or button of a Flex card.
type flexPart struct {
	Type     string          `json:"type"`
	Text     string          `json:"text"`
	Contents json.RawMessage `json:"contents"`
	Header   *flexPart       `json:"header"`
	Hero     *flexPart       `json:"hero"`
	Body     *flexPart       `json:"body"`
	Footer   *flexPart       `json:"footer"`
	Action   *struct {
		Type  string `json:"type"`
		Label string `json:"label"`
		URI   string `json:"uri"`
	} `json:"action"`
}

func (p *flexPart) children() []*flexPart {
	var list []*flexPart
	if json.Unmarshal(p.Contents, &list) == nil {
		return list
	}
	var one flexPart
	if json.Unmarshal(p.Contents, &one) == nil {
		return []*flexPart{&one}
	}
	return nil
}

// lines: the card's words in order, a web link after its text ("Book now: https://…").
func (p *flexPart) lines(out []string) []string {
	if p == nil {
		return out
	}
	link := func(text string) string {
		if p.Action != nil && p.Action.Type == "uri" && p.Action.URI != text {
			if u := strings.ToLower(p.Action.URI); strings.HasPrefix(u, "https://") || strings.HasPrefix(u, "http://") {
				return text + ": " + p.Action.URI
			}
		}
		return text
	}
	switch p.Type {
	case "text":
		text := p.Text
		if text == "" {
			var spans strings.Builder
			for _, span := range p.children() {
				if span != nil {
					spans.WriteString(span.Text)
				}
			}
			text = spans.String()
		}
		if text = strings.TrimSpace(text); text != "" {
			out = append(out, link(text))
		}
		return out
	case "button":
		if p.Action != nil && strings.TrimSpace(p.Action.Label) != "" {
			out = append(out, link(strings.TrimSpace(p.Action.Label)))
		}
		return out
	}
	for _, part := range []*flexPart{p.Header, p.Hero, p.Body, p.Footer} {
		out = part.lines(out)
	}
	for _, child := range p.children() {
		out = child.lines(out)
	}
	return out
}

func labelOf(contentType int, name string) string {
	switch contentType {
	case ContentImage:
		return "image"
	case ContentVideo:
		return "video"
	case ContentAudio:
		return "voice message"
	}
	if name != "" {
		return "document: " + name
	}
	return "document"
}

func fileOf(msg *line.Message, body string) (File, bool) {
	meta := msg.ContentMetadata
	var sealed struct {
		OID         string `json:"OID"`
		FileName    string `json:"fileName"`
		KeyMaterial string `json:"keyMaterial"`
	}
	if strings.HasPrefix(strings.TrimSpace(body), "{") {
		_ = json.Unmarshal([]byte(body), &sealed)
	}
	f := File{OBSPop: meta["OBS_POP"]}
	switch msg.ContentType {
	case ContentImage:
		f.Kind, f.SID = "image", "emi"
	case ContentVideo:
		f.Kind, f.SID = "video", "emv"
	case ContentAudio:
		f.Kind, f.SID = "voice", "ema"
	default:
		f.Kind, f.SID = "document", "emf"
	}
	if public := meta["DOWNLOAD_URL"]; public != "" && msg.ContentType == ContentImage {
		f.Public, f.SID = public, ""
	} else {
		f.OID = meta["OID"]
		if f.OID == "" {
			f.OID = sealed.OID
		}
		if f.OID == "" {
			// plain media lives at r/talk/m/{message id}
			f.OID, f.SID = msg.ID, "m"
			if category(meta) == "original" {
				f.TID = "original"
			}
		} else {
			f.MessageID = msg.ID
		}
	}
	if f.OID == "" && f.Public == "" {
		return f, false
	}
	for _, k := range []string{sealed.KeyMaterial, meta["ENC_KM"]} {
		if k != "" && (len(f.Keys) == 0 || f.Keys[0] != k) {
			f.Keys = append(f.Keys, k)
		}
	}
	f.Size, _ = strconv.ParseInt(strings.TrimSpace(meta["FILE_SIZE"]), 10, 64)
	if ms, err := strconv.Atoi(meta["DURATION"]); err == nil && ms > 0 {
		f.Seconds = (ms + 999) / 1000
	}
	var info struct {
		Width     int    `json:"width"`
		Height    int    `json:"height"`
		Extension string `json:"extension"`
	}
	_ = json.Unmarshal([]byte(meta["MEDIA_CONTENT_INFO"]), &info)
	f.Width, f.Height = info.Width, info.Height
	switch f.Kind {
	case "image":
		f.Mime = mime.TypeByExtension("." + strings.ToLower(info.Extension))
		if !strings.HasPrefix(f.Mime, "image/") {
			f.Mime = "image/jpeg"
		}
	case "video":
		f.Mime = "video/mp4"
	case "voice":
		f.Mime = "audio/mp4"
	default:
		f.Name = sealed.FileName
		if f.Name == "" {
			f.Name = meta["FILE_NAME"]
		}
		if f.Name == "" {
			f.Name = "file"
		}
		if dot := strings.LastIndex(f.Name, "."); dot >= 0 {
			f.Mime = mime.TypeByExtension(strings.ToLower(f.Name[dot:]))
		}
		if f.Mime == "" {
			f.Mime = "application/octet-stream"
		}
	}
	return f, true
}

func category(meta map[string]string) string {
	var info struct {
		Category string `json:"category"`
	}
	_ = json.Unmarshal([]byte(meta["MEDIA_CONTENT_INFO"]), &info)
	return info.Category
}

func locationOf(msg *line.Message, body string) string {
	if l := msg.Location; l != nil {
		return place(l.Title, l.Address, l.Latitude, l.Longitude)
	}
	var p struct {
		Location *struct {
			Title     string      `json:"title"`
			Address   string      `json:"address"`
			Latitude  json.Number `json:"latitude"`
			Longitude json.Number `json:"longitude"`
		} `json:"location"`
	}
	if json.Unmarshal([]byte(body), &p) != nil || p.Location == nil {
		return ""
	}
	lat, err1 := p.Location.Latitude.Float64()
	lon, err2 := p.Location.Longitude.Float64()
	if err1 != nil || err2 != nil {
		return ""
	}
	return place(p.Location.Title, p.Location.Address, lat, lon)
}

// place in the words the WhatsApp bridge uses for a pin ("location: 13.75000,100.50000"), with
// its name when LINE gives one.
func place(title, address string, lat, lon float64) string {
	s := fmt.Sprintf("location: %.5f,%.5f", lat, lon)
	if name := strings.TrimSpace(strings.Join(nonEmpty(title, address), ", ")); name != "" {
		s += " (" + name + ")"
	}
	return s
}

func nonEmpty(xs ...string) []string {
	var out []string
	for _, x := range xs {
		if strings.TrimSpace(x) != "" {
			out = append(out, strings.TrimSpace(x))
		}
	}
	return out
}

func callOf(meta map[string]string) string {
	kind := "voice call"
	if meta["TYPE"] == "V" {
		kind = "video call"
	}
	if ms, err := strconv.Atoi(meta["DURATION"]); err == nil && ms >= 1000 {
		s := ms / 1000
		if s >= 60 {
			return fmt.Sprintf("%s, %dm%02ds", kind, s/60, s%60)
		}
		return fmt.Sprintf("%s, %ds", kind, s)
	}
	return kind + ", not answered"
}

// Download fetches a file and opens it when it is sealed.
func (s *Session) Download(ctx context.Context, f File) ([]byte, error) {
	data, err := callValue(s, ctx, func(c *line.Client) ([]byte, error) {
		if f.Public != "" {
			return c.DownloadOBSPublicResource(ctx, f.Public)
		}
		return c.DownloadOBSWithSIDOptions(ctx, f.OID, f.MessageID, f.SID, line.OBSDownloadOptions{TID: f.TID, OBSPop: f.OBSPop})
	})
	if errors.Is(err, line.ErrOBSObjectNotFound) {
		return nil, ErrGone
	}
	if err != nil {
		return nil, err
	}
	if len(f.Keys) == 0 {
		return data, nil
	}
	var errs []error
	for _, k := range f.Keys {
		out, err := openFile(data, k)
		if err == nil {
			return out, nil
		}
		errs = append(errs, err)
	}
	return nil, fmt.Errorf("open the file: %w", errors.Join(errs...))
}

// openFile is LINE's file encryption: keys from the key material by HKDF-SHA256 ("FileEncryption":
// a 32-byte key, a 32-byte MAC key, a 12-byte nonce), AES-256-CTR, the last 32 bytes a MAC
// (the connector's decryptImageData, which doesn't check it either).
func openFile(data []byte, keyMaterialB64 string) ([]byte, error) {
	keyMaterial, err := base64.StdEncoding.DecodeString(keyMaterialB64)
	if err != nil {
		return nil, fmt.Errorf("key material: %w", err)
	}
	derived := make([]byte, 76)
	if _, err := io.ReadFull(hkdf.New(sha256.New, keyMaterial, nil, []byte("FileEncryption")), derived); err != nil {
		return nil, err
	}
	if len(data) < 32 {
		return nil, errors.New("too short to be a sealed file")
	}
	block, err := aes.NewCipher(derived[:32])
	if err != nil {
		return nil, err
	}
	counter := make([]byte, 16)
	copy(counter, derived[64:76])
	out := make([]byte, len(data)-32)
	cipher.NewCTR(block, counter).XORKeyStream(out, data[:len(data)-32])
	return out, nil
}
