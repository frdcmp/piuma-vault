// pigeon-line: the vault users' LINE for Pigeon, each signed in as a LINE Chrome extension (a sub
// device of the phone) through beeper/line's client (session/), one session per user. The same
// shape as pigeon-whatsapp (whatsapp-bridge/): it holds the sessions (a file each on its volume)
// and nothing else. Every message a session sees, the user's own from the phone included, goes
// to the vault's webhook (signed with the shared secret, tagged with the user), and the vault
// asks it to send, to mark read, or for the QR code and the PIN to sign in with.
//
// Unofficial: LINE's terms don't allow it (13.12, 13.13 of LINE's Terms and Conditions of Use),
// and the account can be suspended. LINE keeps one Chrome-extension session per account: signing
// in here signs the LINE Chrome extension out, and the other way round (the session ends, the
// vault is told: logged_out).
//
// API (Authorization: Bearer <PIGEON_LINE_BRIDGE_SECRET>; /health is open), per vault user:
//
//	GET  /u/{user}/status   {state, account, name, error}: connected, connecting, pairing, pin,
//	                        not_paired
//	GET  /u/{user}/pair     signing in: {state: pairing, qr_png} (scan it with LINE on the phone),
//	                        then {state: pin, pin} (type it on the phone), then {state: connected,
//	                        account, name}; {state: error, error} when it failed (the next call
//	                        starts again)
//	POST /u/{user}/send     {chat, text, reply} → {id, at}; reply: the id of the message it answers
//	POST /u/{user}/send-image  multipart: chat, name, reply, file (a JPEG, PNG or GIF) → {id, at}
//	POST /u/{user}/read     {chat, message}: "Read" up to that message
//	POST /u/{user}/logout   end the session at LINE
//	GET  /u/{user}/contacts the friends list: {contacts: [{mid, name, picture}]}
//	POST /u/{user}/media    a file's details (a message's `files` entry) → the file
//	GET  /u/{user}/avatar?mid=<id>  their profile picture's link {url}, 404 when none
//
// Events to the vault ({type, user, …}): message, history (the latest of each chat, once signed
// in), connected, logged_out.
package main

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/skip2/go-qrcode"

	"piuma-vault/line-bridge/session"
)

func env(k, def string) string {
	if v := strings.TrimSpace(os.Getenv(k)); v != "" {
		return v
	}
	return def
}

func envInt(k string, def int) int {
	n, err := strconv.Atoi(env(k, ""))
	if err != nil {
		return def
	}
	return n
}

// bridge: what the sessions share.
type bridge struct {
	secret  string
	webhook string
	dir     string // one file per user: their session
	// history brought in once signed in: the latest chats, the latest messages of each
	historyChats, historyPerChat int

	mu    sync.Mutex
	users map[string]*user

	out chan []byte
}

// user: one vault user's LINE.
type user struct {
	b  *bridge
	id string

	mu      sync.Mutex
	sess    *session.Session
	stop    context.CancelFunc // ends the session's listening
	login   *login             // signing in, while it is
	lastErr string
}

// login: a sign-in in progress, as /pair shows it.
type login struct {
	state  string // pairing, pin, connected, error
	qrPNG  string
	pin    string
	err    string
	cancel context.CancelFunc
	at     time.Time
}

func main() {
	secret := env("PIGEON_LINE_BRIDGE_SECRET", "")
	if len(secret) < 16 {
		log.Fatal("PIGEON_LINE_BRIDGE_SECRET is required (16 characters at least)")
	}
	dir := filepath.Join(env("LINE_DATA", "/data"), "users")
	if err := os.MkdirAll(dir, 0o700); err != nil {
		log.Fatalf("data: %v", err)
	}
	b := &bridge{
		secret:         secret,
		webhook:        env("PIGEON_WEBHOOK_URL", "http://rust:8080/pigeon/webhooks/line"),
		dir:            dir,
		historyChats:   envInt("LINE_HISTORY_CHATS", 50),
		historyPerChat: envInt("LINE_HISTORY_PER_CHAT", 30),
		users:          map[string]*user{},
		out:            make(chan []byte, 1000),
	}
	go b.deliver()
	b.resume()

	mux := http.NewServeMux()
	mux.HandleFunc("GET /health", func(w http.ResponseWriter, _ *http.Request) { w.Write([]byte("ok")) })
	mux.HandleFunc("GET /u/{user}/status", b.auth((*user).status))
	mux.HandleFunc("GET /u/{user}/pair", b.auth((*user).pair))
	mux.HandleFunc("POST /u/{user}/send", b.auth((*user).send))
	mux.HandleFunc("POST /u/{user}/send-image", b.auth((*user).sendImage))
	mux.HandleFunc("POST /u/{user}/read", b.auth((*user).read))
	mux.HandleFunc("POST /u/{user}/logout", b.auth((*user).logout))
	mux.HandleFunc("GET /u/{user}/contacts", b.auth((*user).contacts))
	mux.HandleFunc("POST /u/{user}/media", b.auth((*user).media))
	mux.HandleFunc("GET /u/{user}/avatar", b.auth((*user).avatar))
	mux.HandleFunc("POST /u/{user}/history", b.auth((*user).historyAgain))
	addr := env("LINE_BIND", ":8080")
	log.Printf("listening on %s, events to %s", addr, b.webhook)
	log.Fatal(http.ListenAndServe(addr, mux))
}

// ── the sessions, one file each ──────────────────────────────────────────

// stored: what a user's file holds. A session signed out keeps its certificate (the next sign-in
// needs no PIN) and loses its tokens.
type stored struct {
	User  string        `json:"user"`
	Saved session.Saved `json:"saved"`
}

func (b *bridge) path(userID string) string {
	sum := sha256.Sum256([]byte(userID))
	return filepath.Join(b.dir, hex.EncodeToString(sum[:16])+".json")
}

func (b *bridge) load(userID string) (session.Saved, bool) {
	raw, err := os.ReadFile(b.path(userID))
	if err != nil {
		return session.Saved{}, false
	}
	var st stored
	if json.Unmarshal(raw, &st) != nil || st.User != userID {
		return session.Saved{}, false
	}
	return st.Saved, true
}

func (b *bridge) keep(userID string, saved session.Saved) error {
	raw, err := json.Marshal(stored{User: userID, Saved: saved})
	if err != nil {
		return err
	}
	p := b.path(userID)
	tmp := p + ".tmp"
	if err := os.WriteFile(tmp, raw, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, p)
}

// signedOut forgets the tokens and keys, keeping the certificate.
func (b *bridge) signedOut(userID string) {
	saved, ok := b.load(userID)
	if !ok {
		return
	}
	if err := b.keep(userID, session.Saved{Mid: saved.Mid, Certificate: saved.Certificate}); err != nil {
		log.Printf("%s: %v", userID, err)
	}
}

// resume: every signed-in session, listening again.
func (b *bridge) resume() {
	entries, err := os.ReadDir(b.dir)
	if err != nil {
		log.Fatalf("sessions: %v", err)
	}
	n := 0
	for _, e := range entries {
		if !strings.HasSuffix(e.Name(), ".json") {
			continue
		}
		raw, err := os.ReadFile(filepath.Join(b.dir, e.Name()))
		if err != nil {
			continue
		}
		var st stored
		if json.Unmarshal(raw, &st) != nil || st.User == "" || st.Saved.AccessToken == "" {
			continue
		}
		b.user(st.User).start(st.Saved, false)
		n++
	}
	log.Printf("%d session(s) resumed", n)
}

// user: the vault user's, made on first use.
func (b *bridge) user(id string) *user {
	b.mu.Lock()
	defer b.mu.Unlock()
	u, ok := b.users[id]
	if !ok {
		u = &user{b: b, id: id}
		b.users[id] = u
	}
	return u
}

// start opens the session and listens, in the background, until it is signed out or stopped.
// fresh: just signed in (its recent history goes to the vault).
func (u *user) start(saved session.Saved, fresh bool) {
	ctx, cancel := context.WithCancel(context.Background())
	u.mu.Lock()
	if u.stop != nil {
		u.stop()
	}
	u.stop, u.lastErr = cancel, ""
	u.mu.Unlock()
	go u.run(ctx, saved, fresh)
}

func (u *user) run(ctx context.Context, saved session.Saved, fresh bool) {
	keep := func(s session.Saved) error { return u.b.keep(u.id, s) }
	for attempt := 0; ctx.Err() == nil; attempt++ {
		sess, err := session.Open(ctx, saved, keep)
		if err == nil {
			u.mu.Lock()
			u.sess, u.lastErr = sess, ""
			u.mu.Unlock()
			cur := sess.Saved()
			u.emit(map[string]any{"type": "connected", "account": cur.Mid, "name": cur.Name})
			log.Printf("%s: connected as %s", u.id, cur.Mid)
			if fresh {
				fresh = false
				go u.history(ctx, sess)
			}
			attempt = 0
			err = sess.Listen(ctx, func(m session.Message) { u.emit(map[string]any{"type": "message", "message": u.message(ctx, sess, m)}) })
			saved = sess.Saved()
			sess.Close()
			u.mu.Lock()
			u.sess = nil
			u.mu.Unlock()
		}
		if ctx.Err() != nil {
			return
		}
		if errors.Is(err, session.ErrSignedOut) {
			log.Printf("%s: LINE signed the session out: sign in again", u.id)
			u.b.signedOut(u.id)
			u.mu.Lock()
			u.lastErr = "LINE signed this session out"
			u.mu.Unlock()
			u.emit(map[string]any{"type": "logged_out", "reason": "LINE signed the session out (the LINE Chrome extension was opened, or the session ended)"})
			return
		}
		msg := "stopped"
		if err != nil {
			msg = err.Error()
		}
		u.mu.Lock()
		u.lastErr = msg
		u.mu.Unlock()
		wait := min(time.Duration(1<<min(attempt, 6))*time.Second, time.Minute)
		log.Printf("%s: %s; again in %s", u.id, msg, wait)
		select {
		case <-ctx.Done():
			return
		case <-time.After(wait):
		}
	}
}

// history: the latest messages of the latest chats, once signed in, for Pigeon to learn from
// (stored, never triaged).
func (u *user) history(ctx context.Context, sess *session.Session) {
	chats, err := sess.Chats(ctx, u.b.historyChats)
	if err != nil {
		log.Printf("%s: history: %v", u.id, err)
		return
	}
	n := 0
	for _, c := range chats {
		msgs, err := sess.Recent(ctx, c.ID, u.b.historyPerChat)
		if err != nil {
			log.Printf("%s: history of %s…: %v", u.id, c.ID[:min(len(c.ID), 6)], err)
			continue
		}
		if len(msgs) == 0 {
			continue
		}
		out := make([]outMessage, 0, len(msgs))
		for _, m := range msgs {
			o := u.message(ctx, sess, m)
			if o.ChatName == "" {
				o.ChatName = c.Name
			}
			out = append(out, o)
		}
		u.emitWait(map[string]any{"type": "history", "messages": out})
		n += len(out)
	}
	log.Printf("%s: history, %d messages of %d chats", u.id, n, len(chats))
}

// historyAgain sends the latest chats' messages again, as at sign-in, in the background: Pigeon
// keeps what it has and takes what it lacks (a chat's name, a message it couldn't read before).
func (u *user) historyAgain(w http.ResponseWriter, _ *http.Request) {
	sess := u.session(w)
	if sess == nil {
		return
	}
	go func() {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Minute)
		defer cancel()
		u.history(ctx, sess)
	}()
	reply(w, http.StatusAccepted, map[string]any{"started": true})
}

// ── what goes to the vault ───────────────────────────────────────────────

type outMessage struct {
	ID         string         `json:"id"`
	Chat       string         `json:"chat"`
	ChatName   string         `json:"chat_name,omitempty"`
	Group      bool           `json:"group"`
	FromMe     bool           `json:"from_me"`
	Sender     string         `json:"sender"` // the person's LINE id ("u…")
	SenderName string         `json:"sender_name,omitempty"`
	Text       string         `json:"text"`
	At         int64          `json:"at"`
	Kinds      []string       `json:"kinds,omitempty"`
	Files      []session.File `json:"files,omitempty"`
	ReplyTo    string         `json:"reply_to,omitempty"`
	// sealed and couldn't be opened (the keys are missing): it says so instead of its words
	Unreadable bool `json:"unreadable,omitempty"`
}

func (u *user) message(ctx context.Context, sess *session.Session, m session.Message) outMessage {
	out := outMessage{
		ID: m.ID, Chat: m.Chat, Group: session.IsGroup(m.Chat),
		FromMe: m.FromMe, Sender: m.From, Text: m.Text, At: m.At.UnixMilli(),
		Kinds: m.Kinds, Files: m.Files, ReplyTo: m.ReplyTo, Unreadable: m.Unreadable,
	}
	if out.Group {
		out.ChatName = sess.GroupName(ctx, m.Chat)
	} else {
		out.ChatName = sess.Person(ctx, m.Chat).Name
	}
	if !m.FromMe {
		out.SenderName = sess.Person(ctx, m.From).Name
	}
	if m.Unreadable {
		out.Kinds = append(out.Kinds, "a sealed LINE message Pigeon couldn't open")
	}
	return out
}

func (u *user) event(v map[string]any) []byte {
	v["user"] = u.id
	body, err := json.Marshal(v)
	if err != nil {
		log.Printf("event: %v", err)
		return nil
	}
	return body
}

// emitWait: an event that mustn't be lost (history): it waits for room instead of being dropped.
func (u *user) emitWait(v map[string]any) {
	if body := u.event(v); body != nil {
		u.b.out <- body
	}
}

func (u *user) emit(v map[string]any) {
	body := u.event(v)
	if body == nil {
		return
	}
	select {
	case u.b.out <- body:
	default:
		log.Printf("event dropped: the vault is behind")
	}
}

// deliver: events to the vault one after the other (in order), each tried until it takes it.
func (b *bridge) deliver() {
	client := &http.Client{Timeout: 30 * time.Second}
	for body := range b.out {
		mac := hmac.New(sha256.New, []byte(b.secret))
		mac.Write(body)
		sig := "sha256=" + hex.EncodeToString(mac.Sum(nil))
		for attempt := 0; ; attempt++ {
			req, _ := http.NewRequest("POST", b.webhook, bytes.NewReader(body))
			req.Header.Set("content-type", "application/json")
			req.Header.Set("x-hub-signature-256", sig)
			resp, err := client.Do(req)
			if err == nil {
				resp.Body.Close()
				if resp.StatusCode < 300 {
					break
				}
				// refused for good (the signature, too large): trying again won't change it
				if resp.StatusCode >= 400 && resp.StatusCode < 500 && resp.StatusCode != 429 {
					log.Printf("to the vault: HTTP %d, event left", resp.StatusCode)
					break
				}
				err = fmt.Errorf("HTTP %d", resp.StatusCode)
			}
			log.Printf("to the vault: %v", err)
			time.Sleep(time.Duration(1<<min(attempt, 6)) * time.Second)
		}
	}
}

// ── the API ──────────────────────────────────────────────────────────────

// auth: the shared secret, then the path's user.
func (b *bridge) auth(h func(*user, http.ResponseWriter, *http.Request)) http.HandlerFunc {
	want := []byte("Bearer " + b.secret)
	return func(w http.ResponseWriter, r *http.Request) {
		if subtle.ConstantTimeCompare([]byte(r.Header.Get("authorization")), want) != 1 {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		id := strings.TrimSpace(r.PathValue("user"))
		if id == "" {
			http.Error(w, "no user", http.StatusBadRequest)
			return
		}
		h(b.user(id), w, r)
	}
}

func reply(w http.ResponseWriter, status int, v any) {
	w.Header().Set("content-type", "application/json")
	w.WriteHeader(status)
	json.NewEncoder(w).Encode(v)
}

func fail(w http.ResponseWriter, status int, err error) {
	reply(w, status, map[string]string{"error": err.Error()})
}

func (u *user) state() map[string]any {
	u.mu.Lock()
	sess, lg, lastErr, listening := u.sess, u.login, u.lastErr, u.stop != nil
	u.mu.Unlock()
	if lg != nil && lg.state != "connected" {
		return map[string]any{"state": lg.state, "error": lg.err}
	}
	if sess != nil {
		s := sess.Saved()
		return map[string]any{"state": "connected", "account": s.Mid, "name": s.Name}
	}
	if saved, ok := u.b.load(u.id); ok && saved.AccessToken != "" && listening {
		return map[string]any{"state": "connecting", "account": saved.Mid, "name": saved.Name, "error": lastErr}
	}
	return map[string]any{"state": "not_paired", "error": lastErr}
}

func (u *user) status(w http.ResponseWriter, _ *http.Request) {
	reply(w, http.StatusOK, u.state())
}

// session: the user's, when it is connected.
func (u *user) session(w http.ResponseWriter) *session.Session {
	u.mu.Lock()
	sess := u.sess
	u.mu.Unlock()
	if sess == nil {
		fail(w, http.StatusServiceUnavailable, errors.New("LINE isn't connected: connect it in the Inbox's settings"))
	}
	return sess
}

// pair: where the sign-in is, starting it when none is running.
func (u *user) pair(w http.ResponseWriter, _ *http.Request) {
	u.mu.Lock()
	if u.sess != nil && (u.login == nil || u.login.state == "connected") {
		s := u.sess.Saved()
		u.login = nil
		u.mu.Unlock()
		reply(w, http.StatusOK, map[string]any{"state": "connected", "account": s.Mid, "name": s.Name})
		return
	}
	lg := u.login
	if lg == nil || lg.state == "error" || time.Since(lg.at) > 10*time.Minute {
		if lg != nil && lg.cancel != nil {
			lg.cancel()
		}
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Minute)
		lg = &login{state: "starting", cancel: cancel, at: time.Now()}
		u.login = lg
		go u.signIn(ctx, lg)
	}
	view := *lg
	u.mu.Unlock()
	switch view.state {
	case "pairing":
		reply(w, http.StatusOK, map[string]any{"state": "pairing", "qr_png": view.qrPNG})
	case "pin":
		reply(w, http.StatusOK, map[string]any{"state": "pin", "pin": view.pin})
	case "error":
		reply(w, http.StatusOK, map[string]any{"state": "error", "error": view.err})
	case "connected":
		// signed in, the session opening
		reply(w, http.StatusOK, map[string]any{"state": "connecting"})
	default:
		reply(w, http.StatusOK, map[string]any{"state": "pairing"})
	}
}

func (u *user) set(lg *login, change func(*login)) {
	u.mu.Lock()
	defer u.mu.Unlock()
	change(lg)
}

// signIn: the QR code, the PIN, the session; the session listening once signed in.
func (u *user) signIn(ctx context.Context, lg *login) {
	defer lg.cancel()
	failWith := func(err error) {
		log.Printf("%s: signing in: %v", u.id, err)
		u.set(lg, func(l *login) { l.state, l.err = "error", err.Error() })
	}
	certificate := ""
	if saved, ok := u.b.load(u.id); ok {
		certificate = saved.Certificate
	}
	q, link, err := session.StartQR(ctx, certificate)
	if err != nil {
		failWith(err)
		return
	}
	defer q.Close()
	png, err := qrcode.Encode(link, qrcode.Medium, 320)
	if err != nil {
		failWith(err)
		return
	}
	u.set(lg, func(l *login) { l.state, l.qrPNG = "pairing", base64.StdEncoding.EncodeToString(png) })
	if err := q.WaitScanned(ctx); err != nil {
		failWith(fmt.Errorf("the QR code wasn't scanned: %w", err))
		return
	}
	pin, err := q.PIN(ctx)
	if err != nil {
		failWith(err)
		return
	}
	if pin != "" {
		u.set(lg, func(l *login) { l.state, l.pin, l.qrPNG = "pin", pin, "" })
		if err := q.WaitPIN(ctx); err != nil {
			failWith(fmt.Errorf("the PIN wasn't entered: %w", err))
			return
		}
	}
	saved, err := q.Finish(ctx)
	if err != nil {
		failWith(err)
		return
	}
	if err := u.b.keep(u.id, *saved); err != nil {
		failWith(err)
		return
	}
	log.Printf("%s: signed in as %s", u.id, saved.Mid)
	u.set(lg, func(l *login) { l.state, l.pin = "connected", "" })
	u.start(*saved, true)
}

func (u *user) send(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Chat  string `json:"chat"`
		Text  string `json:"text"`
		Reply string `json:"reply"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&req); err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	if !validChat(req.Chat) {
		fail(w, http.StatusBadRequest, fmt.Errorf("chat: a LINE id (u…, c… or r…), not %q", req.Chat))
		return
	}
	if strings.TrimSpace(req.Text) == "" {
		fail(w, http.StatusBadRequest, errors.New("text is empty"))
		return
	}
	sess := u.session(w)
	if sess == nil {
		return
	}
	m, err := sess.SendText(r.Context(), req.Chat, req.Text, req.Reply)
	if err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	reply(w, http.StatusOK, map[string]any{"id": m.ID, "at": m.At.UnixMilli()})
}

// sendImage: a picture to a chat, its own message (a caption is sent apart, as text).
func (u *user) sendImage(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, session.MaxImage+1<<20)
	if err := r.ParseMultipartForm(session.MaxImage + 1<<20); err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	chat := r.FormValue("chat")
	if !validChat(chat) {
		fail(w, http.StatusBadRequest, fmt.Errorf("chat: a LINE id (u…, c… or r…), not %q", chat))
		return
	}
	f, _, err := r.FormFile("file")
	if err != nil {
		fail(w, http.StatusBadRequest, fmt.Errorf("file: %w", err))
		return
	}
	defer f.Close()
	data, err := io.ReadAll(f)
	if err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	sess := u.session(w)
	if sess == nil {
		return
	}
	m, err := sess.SendImage(r.Context(), chat, data, r.FormValue("name"), r.FormValue("reply"))
	if err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	reply(w, http.StatusOK, map[string]any{"id": m.ID, "at": m.At.UnixMilli()})
}

// validChat: a LINE id for a person, a group or a room, so it is safe in a path or a query. The
// classic form is "u", "c" or "r" and 32 lowercase hex digits; LINE's Chrome gateway gives
// "U", "C" or "R" and 43 base64url characters.
func validChat(chat string) bool {
	if len(chat) == 33 && strings.IndexByte("ucr", chat[0]) >= 0 {
		return strings.Trim(chat[1:], "0123456789abcdef") == ""
	}
	if len(chat) == 44 && strings.IndexByte("UCR", chat[0]) >= 0 {
		return strings.Trim(chat[1:], "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-") == ""
	}
	return false
}

func (u *user) read(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Chat    string `json:"chat"`
		Message string `json:"message"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&req); err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	if !validChat(req.Chat) || req.Message == "" {
		fail(w, http.StatusBadRequest, errors.New("chat and message are needed"))
		return
	}
	sess := u.session(w)
	if sess == nil {
		return
	}
	if err := sess.Read(r.Context(), req.Chat, req.Message); err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	reply(w, http.StatusOK, map[string]any{"ok": true})
}

func (u *user) logout(w http.ResponseWriter, r *http.Request) {
	u.mu.Lock()
	sess, stop := u.sess, u.stop
	if u.login != nil && u.login.cancel != nil {
		u.login.cancel()
	}
	u.login, u.stop = nil, nil
	u.mu.Unlock()
	if sess != nil {
		if err := sess.Logout(r.Context()); err != nil {
			log.Printf("%s: LINE logout: %v", u.id, err)
		}
	}
	if stop != nil {
		stop()
	}
	u.b.signedOut(u.id)
	reply(w, http.StatusOK, map[string]any{"ok": true})
}

func (u *user) contacts(w http.ResponseWriter, r *http.Request) {
	sess := u.session(w)
	if sess == nil {
		return
	}
	friends, err := sess.Friends(r.Context())
	if err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	reply(w, http.StatusOK, map[string]any{"contacts": friends})
}

// media: a file of a message, fetched from LINE and opened, by the details its `files` entry
// carried.
func (u *user) media(w http.ResponseWriter, r *http.Request) {
	var f session.File
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&f); err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	sess := u.session(w)
	if sess == nil {
		return
	}
	data, err := sess.Download(r.Context(), f)
	if errors.Is(err, session.ErrGone) {
		fail(w, http.StatusGone, err)
		return
	}
	if err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	if f.Mime != "" {
		w.Header().Set("Content-Type", f.Mime)
	}
	w.Header().Set("Content-Length", strconv.Itoa(len(data)))
	w.Write(data)
}

// avatar: a person's profile picture, a link LINE serves.
func (u *user) avatar(w http.ResponseWriter, r *http.Request) {
	mid := strings.TrimSpace(r.URL.Query().Get("mid"))
	if !validChat(mid) || (mid[0] != 'u' && mid[0] != 'U') {
		fail(w, http.StatusBadRequest, errors.New("mid: a person's LINE id"))
		return
	}
	sess := u.session(w)
	if sess == nil {
		return
	}
	p := sess.Person(r.Context(), mid)
	if p.Picture == "" {
		fail(w, http.StatusNotFound, errors.New("no picture"))
		return
	}
	reply(w, http.StatusOK, map[string]any{"url": p.Picture})
}
