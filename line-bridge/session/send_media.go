package session

// Sending a picture, as LINE's own apps do (beeper/line's connector, send_message.go): in a chat
// LINE wants it sealed in ("determineMediaMessageFlow" 2), the picture is encrypted with a key of
// its own, uploaded to LINE's object storage (OBS) with a smaller preview, and the message carries
// the object's id, the key sealed in its payload; otherwise the message goes first and the
// picture is uploaded after it, under the message's id.

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"image"
	_ "image/gif" // image.Decode knows a GIF by it
	"image/jpeg"
	_ "image/png" // and a PNG
	"io"
	"strconv"
	"strings"

	"github.com/beeper/line/pkg/e2ee"
	"github.com/beeper/line/pkg/line"
	"golang.org/x/crypto/hkdf"
)

// MaxImage is the largest picture LINE takes as one (its apps send a bigger one as a file).
const MaxImage = 10 << 20

// previewSide is the longest side of a picture's preview, in pixels (LINE's apps' 1280).
const previewSide = 1280

// flowSealed is determineMediaMessageFlow's answer for "seal it in": 1 is plain.
const flowSealed = 2

// SendImage sends a picture (JPEG, PNG or GIF: data, its name shown with it) to a chat, sealed when
// the chat can be, answering replyTo ("" for none). A picture carries no words: a caption is a
// message of its own.
func (s *Session) SendImage(ctx context.Context, chat string, data []byte, name, replyTo string) (Message, error) {
	if len(data) == 0 || len(data) > MaxImage {
		return Message{}, fmt.Errorf("a picture of 1 byte to %d MB, not %d bytes", MaxImage>>20, len(data))
	}
	_, format, err := image.DecodeConfig(bytes.NewReader(data))
	if err != nil {
		return Message{}, fmt.Errorf("not a picture LINE shows (JPEG, PNG or GIF): %w", err)
	}
	ext := map[string]string{"jpeg": "jpg", "png": "png", "gif": "gif"}[format]
	if ext == "" {
		return Message{}, fmt.Errorf("a %s picture: LINE shows JPEG, PNG and GIF", format)
	}
	if strings.TrimSpace(name) == "" {
		name = "image." + ext
	}
	preview, width, height, perr := previewOf(data)

	plain := s.Saved().NoE2EE || !s.sealsMedia(ctx, chat)
	meta := map[string]string{
		"contentType": strconv.Itoa(ContentImage),
		"FILE_NAME":   name,
	}
	var payload []byte
	var chunks []string
	var peerKey int
	if !plain {
		sealed, km, err := sealFile(data)
		if err != nil {
			return Message{}, fmt.Errorf("encrypt the picture: %w", err)
		}
		oid, err := callValue(s, ctx, func(c *line.Client) (string, error) { return c.UploadOBS(sealed) })
		if err != nil {
			return Message{}, fmt.Errorf("upload the picture: %w", err)
		}
		if perr == nil {
			if p, err := sealWith(preview, km); err == nil {
				if s.call(ctx, func(c *line.Client) error { return c.UploadOBSWithOID(p, oid+"__ud-preview") }) == nil {
					meta["MEDIA_THUMB_INFO"] = thumbInfo(width, height)
				}
			}
		}
		meta["OID"], meta["SID"], meta["ENC_KM"] = oid, "emi", km
		meta["FILE_SIZE"] = strconv.Itoa(len(sealed))
		meta["MEDIA_CONTENT_INFO"] = contentInfo(len(sealed), ext, format == "gif")
		payload, _ = json.Marshal(map[string]string{"keyMaterial": km})
		if chunks, peerKey, err = s.seal(ctx, chat, ContentImage, payload, false); err != nil {
			return Message{}, err
		}
		// the chat can't be sealed after all (a member with Letter Sealing off): as plain
		plain = chunks == nil
	}
	if plain {
		for _, k := range []string{"OID", "SID", "ENC_KM", "MEDIA_THUMB_INFO"} {
			delete(meta, k)
		}
		meta["FILE_SIZE"] = strconv.Itoa(len(data))
		meta["MEDIA_CONTENT_INFO"] = contentInfo(len(data), ext, format == "gif")
		if perr == nil {
			meta["MEDIA_THUMB_INFO"] = thumbInfo(width, height)
		}
	}

	msg := s.outgoing(chat, ContentImage, meta, replyTo)
	if !plain {
		msg.Chunks = chunks
		meta["e2eeVersion"] = strconv.Itoa(e2ee.ChunksVersion(chunks))
	}
	sent, err := s.post(ctx, msg, payload, peerKey)
	if err != nil {
		return Message{}, err
	}
	if plain {
		// the message is there already: the picture goes up under its id
		if err := s.call(ctx, func(c *line.Client) error { return c.UploadOBSPlain(data, sent.ID, "image") }); err != nil {
			return Message{}, fmt.Errorf("the message went, its picture didn't upload: %w", err)
		}
	}
	return Message{
		ID: sent.ID, Chat: chat, From: msg.From, FromMe: true, ContentType: ContentImage,
		Sealed: !plain, ReplyTo: replyTo, At: sentAt(sent, msg),
	}, nil
}

// sealsMedia: whether LINE wants a picture sealed in this chat. When it can't say, sealed, as
// beeper/line does.
func (s *Session) sealsMedia(ctx context.Context, chat string) bool {
	flow, err := callValue(s, ctx, func(c *line.Client) (*line.MediaMessageFlowResponse, error) {
		return c.DetermineMediaMessageFlow(chat)
	})
	if err != nil || flow == nil {
		return true
	}
	f, ok := flow.FlowMap[strconv.Itoa(ContentImage)]
	return !ok || f == flowSealed
}

// sealFile encrypts a file as LINE does (AES-256-CTR, the keys from a fresh 32-byte key material
// by HKDF-SHA256 "FileEncryption", an HMAC-SHA256 of the result after it): the sealed bytes and
// the key material, base64.
func sealFile(data []byte) ([]byte, string, error) {
	km := make([]byte, 32)
	if _, err := io.ReadFull(rand.Reader, km); err != nil {
		return nil, "", err
	}
	kmB64 := base64.StdEncoding.EncodeToString(km)
	sealed, err := sealWith(data, kmB64)
	return sealed, kmB64, err
}

// sealWith encrypts data with a key material already chosen (a preview goes with its picture's).
func sealWith(data []byte, kmB64 string) ([]byte, error) {
	km, err := base64.StdEncoding.DecodeString(kmB64)
	if err != nil {
		return nil, err
	}
	keys := make([]byte, 76)
	if _, err := io.ReadFull(hkdf.New(sha256.New, km, nil, []byte("FileEncryption")), keys); err != nil {
		return nil, err
	}
	encKey, macKey, nonce := keys[:32], keys[32:64], keys[64:76]
	block, err := aes.NewCipher(encKey)
	if err != nil {
		return nil, err
	}
	counter := make([]byte, aes.BlockSize)
	copy(counter, nonce)
	out := make([]byte, len(data), len(data)+sha256.Size)
	cipher.NewCTR(block, counter).XORKeyStream(out, data)
	mac := hmac.New(sha256.New, macKey)
	mac.Write(out)
	return mac.Sum(out), nil
}

// previewOf: a JPEG of the picture at most previewSide on its longest side, and its size.
func previewOf(data []byte) ([]byte, int, int, error) {
	img, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		return nil, 0, 0, err
	}
	small := shrink(img, previewSide)
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, small, &jpeg.Options{Quality: 60}); err != nil {
		return nil, 0, 0, err
	}
	b := small.Bounds()
	return buf.Bytes(), b.Dx(), b.Dy(), nil
}

// shrink scales a picture down to at most side on its longest side (each new pixel the average of
// the ones it covers); one already small enough is kept.
func shrink(img image.Image, side int) image.Image {
	b := img.Bounds()
	w, h := b.Dx(), b.Dy()
	if w <= side && h <= side {
		return img
	}
	nw, nh := side, h*side/w
	if h > w {
		nw, nh = w*side/h, side
	}
	nw, nh = max(nw, 1), max(nh, 1)
	out := image.NewRGBA(image.Rect(0, 0, nw, nh))
	for y := 0; y < nh; y++ {
		y0, y1 := b.Min.Y+y*h/nh, b.Min.Y+max((y+1)*h/nh, y*h/nh+1)
		for x := 0; x < nw; x++ {
			x0, x1 := b.Min.X+x*w/nw, b.Min.X+max((x+1)*w/nw, x*w/nw+1)
			var r, g, bl, a, n uint64
			for sy := y0; sy < y1; sy++ {
				for sx := x0; sx < x1; sx++ {
					cr, cg, cb, ca := img.At(sx, sy).RGBA()
					r, g, bl, a, n = r+uint64(cr), g+uint64(cg), bl+uint64(cb), a+uint64(ca), n+1
				}
			}
			i := out.PixOffset(x, y)
			out.Pix[i], out.Pix[i+1], out.Pix[i+2], out.Pix[i+3] = uint8(r/n>>8), uint8(g/n>>8), uint8(bl/n>>8), uint8(a/n>>8)
		}
	}
	return out
}

func thumbInfo(w, h int) string {
	b, _ := json.Marshal(map[string]int{"width": w, "height": h})
	return string(b)
}

func contentInfo(size int, ext string, animated bool) string {
	info := map[string]any{"category": "original", "fileSize": size, "extension": ext}
	if animated {
		info["animated"] = true
	}
	b, _ := json.Marshal(info)
	return string(b)
}
