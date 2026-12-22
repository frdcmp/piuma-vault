// probe: one LINE account through the session package, by hand, without the vault. The first
// check of the LINE connector (is the client usable without Matrix, does a login hold, do
// messages come and go), and later a diagnostic for when LINE changes something.
//
//	probe login            sign in: a QR code to scan with LINE on the phone (qr.png and the link),
//	                       then a PIN to type on the phone; the session is kept in the data folder
//	probe chats [N]        the N latest chats (default 20): id, name, unread, the last message
//	probe listen           every message as it comes, one JSON line each, until Ctrl+C
//	probe send <chat> <text…>  send a text to a chat id (from `chats`)
//	probe logout           end the session at LINE and forget it
//
// The data folder is $LINE_DATA, else ./data (gitignored): session.json holds the account's
// tokens and its encryption keys. Never commit it, never paste it anywhere.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/signal"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"

	"github.com/skip2/go-qrcode"

	"piuma-vault/line-bridge/session"
)

func dataDir() string {
	if d := os.Getenv("LINE_DATA"); d != "" {
		return d
	}
	return "data"
}

func sessionPath() string { return filepath.Join(dataDir(), "session.json") }

func load() (session.Saved, error) {
	var saved session.Saved
	b, err := os.ReadFile(sessionPath())
	if errors.Is(err, os.ErrNotExist) {
		return saved, errors.New("not signed in: run `probe login` first")
	}
	if err != nil {
		return saved, err
	}
	return saved, json.Unmarshal(b, &saved)
}

func keep(saved session.Saved) error {
	if err := os.MkdirAll(dataDir(), 0o700); err != nil {
		return err
	}
	b, err := json.MarshalIndent(saved, "", "  ")
	if err != nil {
		return err
	}
	tmp := sessionPath() + ".tmp"
	if err := os.WriteFile(tmp, b, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, sessionPath())
}

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if len(os.Args) < 2 {
		usage()
	}
	var err error
	switch os.Args[1] {
	case "login":
		err = login(ctx)
	case "chats":
		n := 20
		if len(os.Args) > 2 {
			n, _ = strconv.Atoi(os.Args[2])
		}
		err = withSession(ctx, func(s *session.Session) error { return chats(ctx, s, n) })
	case "listen":
		err = withSession(ctx, func(s *session.Session) error { return listen(ctx, s) })
	case "send":
		if len(os.Args) < 4 {
			usage()
		}
		err = withSession(ctx, func(s *session.Session) error {
			m, err := s.SendText(ctx, os.Args[2], strings.Join(os.Args[3:], " "), "")
			if err == nil {
				printJSON(m)
			}
			return err
		})
	case "logout":
		err = withSession(ctx, func(s *session.Session) error {
			if err := s.Logout(ctx); err != nil {
				fmt.Fprintln(os.Stderr, "LINE logout:", err)
			}
			return os.Remove(sessionPath())
		})
	default:
		usage()
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "error:", err)
		os.Exit(1)
	}
}

func usage() {
	fmt.Fprintln(os.Stderr, "usage: probe login | chats [N] | listen | send <chat> <text…> | logout")
	os.Exit(2)
}

func withSession(ctx context.Context, do func(*session.Session) error) error {
	saved, err := load()
	if err != nil {
		return err
	}
	s, err := session.Open(ctx, saved, keep)
	if err != nil {
		return err
	}
	defer s.Close()
	return do(s)
}

func login(ctx context.Context) error {
	certificate := ""
	if saved, err := load(); err == nil {
		certificate = saved.Certificate
	}
	q, link, err := session.StartQR(ctx, certificate)
	if err != nil {
		return err
	}
	defer q.Close()
	if err := os.MkdirAll(dataDir(), 0o700); err != nil {
		return err
	}
	png := filepath.Join(dataDir(), "qr.png")
	if err := qrcode.WriteFile(link, qrcode.Medium, 512, png); err != nil {
		return err
	}
	defer os.Remove(png)
	fmt.Println("Scan the QR code with LINE on the phone (it's in", png+"), or open this link on the phone:")
	fmt.Println(link)
	if art, err := qrcode.New(link, qrcode.Low); err == nil {
		fmt.Println(art.ToSmallString(false))
	}
	if err := q.WaitScanned(ctx); err != nil {
		if ctx.Err() != nil {
			return errors.New("stopped before the QR code was scanned")
		}
		return fmt.Errorf("waiting for the scan: %w", err)
	}
	pin, err := q.PIN(ctx)
	if err != nil {
		return err
	}
	if pin != "" {
		fmt.Printf("\nType this PIN in LINE on the phone: %s\n\n", pin)
		if err := q.WaitPIN(ctx); err != nil {
			return fmt.Errorf("waiting for the PIN: %w", err)
		}
	}
	saved, err := q.Finish(ctx)
	if err != nil {
		return err
	}
	if err := keep(*saved); err != nil {
		return err
	}
	fmt.Printf("Signed in as %s (%s); Letter Sealing %s, %d own key(s). Session in %s.\n",
		saved.Name, saved.Mid, map[bool]string{true: "off", false: "on"}[saved.NoE2EE], len(saved.ExportedKeyMap), sessionPath())
	return nil
}

func chats(ctx context.Context, s *session.Session, n int) error {
	list, err := s.Chats(ctx, n)
	if err != nil {
		return err
	}
	for _, c := range list {
		last := ""
		if c.Last != nil {
			last = c.Last.Text
			if c.Last.Unreadable {
				last = "(sealed, couldn't open)"
			} else if last == "" {
				last = fmt.Sprintf("(content type %d)", c.Last.ContentType)
			}
			if len([]rune(last)) > 60 {
				last = string([]rune(last)[:60]) + "…"
			}
		}
		kind := "person"
		if c.Group {
			kind = "group"
		}
		fmt.Printf("%s  %-6s %-24q unread %-3d %s  %s\n", c.ID, kind, c.Name, c.Unread, c.At.Format("2006-01-02 15:04"), last)
	}
	return nil
}

func listen(ctx context.Context, s *session.Session) error {
	fmt.Fprintln(os.Stderr, "listening; Ctrl+C to stop")
	return s.Listen(ctx, func(m session.Message) { printJSON(m) })
}

func printJSON(v any) {
	b, _ := json.Marshal(v)
	fmt.Println(string(b))
}
