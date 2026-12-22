package session

import (
	"bytes"
	"image"
	"image/color"
	"image/png"
	"testing"
)

// A picture sealed for sending opens with the same key, as a received one does, and seals the
// same again with it (its preview is sealed with its key).
func TestASealedPictureOpensWithItsKey(t *testing.T) {
	data := bytes.Repeat([]byte("a picture's bytes "), 1000)
	sealed, km, err := sealFile(data)
	if err != nil {
		t.Fatal(err)
	}
	if len(sealed) != len(data)+32 || bytes.Equal(sealed[:len(data)], data) {
		t.Fatalf("sealed: %d bytes, the data's %d and an HMAC expected", len(sealed), len(data))
	}
	opened, err := openFile(sealed, km)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(opened, data) {
		t.Fatal("opened isn't the picture")
	}
	// the last 32 bytes: the HMAC-SHA256 of the rest, with the MAC key from the key material
	again, err := sealWith(data, km)
	if err != nil || !bytes.Equal(again, sealed) {
		t.Fatal("the same key material sealed it differently")
	}
}

// A preview keeps the picture's shape, at most previewSide on its longest side.
func TestAPreviewIsSmallAndKeepsItsShape(t *testing.T) {
	for _, c := range []struct{ w, h, ww, wh int }{{4000, 3000, 1280, 960}, {600, 2560, 300, 1280}, {800, 600, 800, 600}} {
		img := image.NewRGBA(image.Rect(0, 0, c.w, c.h))
		for i := range img.Pix {
			img.Pix[i] = 200
		}
		img.Set(0, 0, color.RGBA{255, 0, 0, 255})
		var buf bytes.Buffer
		if err := png.Encode(&buf, img); err != nil {
			t.Fatal(err)
		}
		p, w, h, err := previewOf(buf.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		if w != c.ww || h != c.wh {
			t.Errorf("%dx%d: a %dx%d preview, %dx%d expected", c.w, c.h, w, h, c.ww, c.wh)
		}
		if cfg, format, err := image.DecodeConfig(bytes.NewReader(p)); err != nil || format != "jpeg" || cfg.Width != w {
			t.Errorf("%dx%d: the preview isn't a %d wide JPEG (%v %s)", c.w, c.h, w, err, format)
		}
	}
}
