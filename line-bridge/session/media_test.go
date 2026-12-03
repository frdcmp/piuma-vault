package session

import (
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"crypto/sha256"
	"encoding/base64"
	"io"
	"testing"

	"golang.org/x/crypto/hkdf"

	"github.com/beeper/line/pkg/line"
)

// seal is LINE's file encryption as openFile undoes it, with a MAC-sized tail.
func seal(t *testing.T, plain []byte, keyMaterial []byte) []byte {
	t.Helper()
	derived := make([]byte, 76)
	if _, err := io.ReadFull(hkdf.New(sha256.New, keyMaterial, nil, []byte("FileEncryption")), derived); err != nil {
		t.Fatal(err)
	}
	block, err := aes.NewCipher(derived[:32])
	if err != nil {
		t.Fatal(err)
	}
	counter := make([]byte, 16)
	copy(counter, derived[64:76])
	out := make([]byte, len(plain))
	cipher.NewCTR(block, counter).XORKeyStream(out, plain)
	return append(out, bytes.Repeat([]byte{0xAA}, 32)...)
}

func TestASealedFileOpens(t *testing.T) {
	km := bytes.Repeat([]byte{7}, 32)
	plain := []byte("a photo's bytes, more than one AES block long")
	got, err := openFile(seal(t, plain, km), base64.StdEncoding.EncodeToString(km))
	if err != nil || !bytes.Equal(got, plain) {
		t.Fatalf("openFile = %q, %v", got, err)
	}
	if _, err := openFile([]byte("short"), base64.StdEncoding.EncodeToString(km)); err == nil {
		t.Fatal("a file shorter than its MAC opened")
	}
	if _, err := openFile(seal(t, plain, km), "not base64!"); err == nil {
		t.Fatal("bad key material accepted")
	}
}

func TestWhatAMessageHolds(t *testing.T) {
	msg := func(contentType int, meta map[string]string) *line.Message {
		return &line.Message{ID: "600001", ContentType: contentType, ContentMetadata: meta}
	}
	// a sealed image: its OID and key in the opened body
	kinds, files := contentOf(msg(ContentImage, map[string]string{"MEDIA_CONTENT_INFO": `{"width":800,"height":600,"extension":"png"}`}),
		`{"OID":"obs-1","keyMaterial":"a2V5"}`)
	if len(kinds) != 0 || len(files) != 1 {
		t.Fatalf("image: %v %v", kinds, files)
	}
	f := files[0]
	if f.Kind != "image" || f.OID != "obs-1" || f.SID != "emi" || f.MessageID != "600001" || f.Mime != "image/png" || f.Width != 800 || len(f.Keys) != 1 {
		t.Fatalf("sealed image: %+v", f)
	}
	// a plain voice message: kept at r/talk/m/{message id}
	_, files = contentOf(msg(ContentAudio, map[string]string{"DURATION": "4200"}), "")
	if f := files[0]; f.Kind != "voice" || f.OID != "600001" || f.SID != "m" || f.MessageID != "" || f.Seconds != 5 || len(f.Keys) != 0 {
		t.Fatalf("plain voice: %+v", f)
	}
	// a sealed file: its name in the body, its key in the metadata
	_, files = contentOf(msg(ContentFile, map[string]string{"OID": "obs-2", "ENC_KM": "a2V5", "FILE_SIZE": "1234"}), `{"fileName":"Plan.pdf"}`)
	if f := files[0]; f.Name != "Plan.pdf" || f.Mime != "application/pdf" || f.SID != "emf" || f.Size != 1234 || len(f.Keys) != 1 {
		t.Fatalf("file: %+v", f)
	}
	// what isn't a file, in words
	for _, c := range []struct {
		m    *line.Message
		body string
		want string
	}{
		{msg(ContentSticker, map[string]string{"STKID": "1"}), "", "sticker"},
		{msg(ContentLocation, nil), `{"location":{"title":"Home","latitude":13.75,"longitude":100.5}}`, "location: 13.75000,100.50000 (Home)"},
		{msg(ContentContact, map[string]string{"displayName": "Anna"}), "", "contact: Anna"},
		{msg(ContentCall, map[string]string{"TYPE": "V", "DURATION": "125000"}), "", "video call, 2m05s"},
		{msg(ContentCall, map[string]string{"TYPE": "A"}), "", "voice call, not answered"},
	} {
		kinds, files := contentOf(c.m, c.body)
		if len(files) != 0 || len(kinds) != 1 || kinds[0] != c.want {
			t.Errorf("content %d: %v %v, want %q", c.m.ContentType, kinds, files, c.want)
		}
	}
}

func TestAChatsKind(t *testing.T) {
	for mid, want := range map[string]int{"u01": toUser, "c01": toGroup, "R01": toRoom, "": toUser} {
		if got := toTypeOf(mid); got != want {
			t.Errorf("toTypeOf(%q) = %d, want %d", mid, got, want)
		}
	}
}

func TestACardsWords(t *testing.T) {
	card := `{"type":"bubble","hero":{"type":"image","url":"https://x/y.png"},
		"body":{"type":"box","contents":[{"type":"text","text":"A NEW STANDARD"},{"type":"text","contents":[{"type":"span","text":"Two "},{"type":"span","text":"bedrooms"}]}]},
		"footer":{"type":"box","contents":[{"type":"button","action":{"type":"uri","label":"See more","uri":"https://example.com/a"}},{"type":"button","action":{"type":"postback","label":"Later"}}]}}`
	m := &line.Message{ContentType: ContentFlex, ContentMetadata: map[string]string{"FLEX_JSON": card, "ALT_TEXT": "preview"}}
	if got, want := richText(m), "A NEW STANDARD\nTwo bedrooms\nSee more: https://example.com/a\nLater"; got != want {
		t.Errorf("richText = %q, want %q", got, want)
	}
	m.ContentMetadata["FLEX_JSON"] = "{"
	if got := richText(m); got != "preview" {
		t.Errorf("a broken card: %q, want its preview", got)
	}
	if got := richText(&line.Message{ContentType: ContentSticker, ContentMetadata: map[string]string{"ALT_TEXT": "x"}}); got != "" {
		t.Errorf("a sticker has no rich text: %q", got)
	}
	if !IsGroup("CAbc") || !IsGroup("c01") || !IsGroup("R01") || IsGroup("UAbc") {
		t.Error("IsGroup")
	}
}
