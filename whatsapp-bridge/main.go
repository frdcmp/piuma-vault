// pigeon-whatsapp: the vault users' WhatsApp for Pigeon, each as a linked device (like WhatsApp
// Web) through whatsmeow, one session per user. It holds the sessions (SQLite on its volume) and
// nothing else: every message a session sees, the user's own from the phone included, goes to
// the vault's webhook (signed with the shared secret, tagged with the user), and the vault asks it
// to send, to show "typing…", or for the QR code to pair with.
//
// A session stays offline (no "online" to the user's contacts, and their phone keeps its
// notifications); it goes online only while Pigeon is writing an auto reply, which is also when
// WhatsApp tells it the other person is typing (passed on, so Pigeon waits for them to finish).
//
// API (Authorization: Bearer <PIGEON_WHATSAPP_BRIDGE_SECRET>; /health is open), per vault user:
//
//	GET  /u/{user}/status   {state, phone, name}
//	GET  /u/{user}/pair     the QR code to scan (pairing starts if it isn't), or connected
//	POST /u/{user}/send     {chat, text, reply} → {id, at}; reply: the message it answers
//	                        ({message, from_me, sender, text, kind, name}), sent as WhatsApp's quote
//	POST /u/{user}/send-location {chat, lat, lon} → {id, at}: a place, as WhatsApp's own pin
//	POST /u/{user}/typing   {chat, on}
//	POST /u/{user}/read     {chat, messages: [{id, sender}]}: read receipts (Pigeon's ids, "+<number>")
//	POST /u/{user}/logout
//	GET  /u/{user}/contacts the address book: {contacts: [{phone, name, push, business}]}
//	POST /u/{user}/media    a file's download details (a message's `files` entry) → the file
//	GET  /u/{user}/avatar?phone=+<number>  their profile picture's link {url, id}, 404 when none
package main

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"database/sql"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"image"
	"image/jpeg"
	_ "image/png"
	"io"
	"log"
	"math"
	"net/http"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/skip2/go-qrcode"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waCompanionReg"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/store"
	"go.mau.fi/whatsmeow/store/sqlstore"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	waLog "go.mau.fi/whatsmeow/util/log"
	"google.golang.org/protobuf/proto"
	_ "modernc.org/sqlite"
)

// How long a session stays online after Pigeon last asked for "typing…" or sent.
const onlineFor = 45 * time.Second

// bridge: what the sessions share.
type bridge struct {
	secret  string
	webhook string
	// history brought in on pairing: messages of the last days, the latest per chat (0: all)
	historyDays    int
	historyPerChat int

	db    *sql.DB
	store *sqlstore.Container
	log   waLog.Logger

	mu       sync.Mutex
	sessions map[string]*session

	out chan []byte
}

// session: one vault user's WhatsApp.
type session struct {
	b    *bridge
	user string

	mu      sync.Mutex
	cli     *whatsmeow.Client
	pairing bool
	qr      string
	online  *time.Timer
	groups  map[types.JID]string
	// where each message they sent came from, as WhatsApp addresses it: its read receipt goes there
	origins map[types.MessageID]origin
	// when each group's members were last asked for (who a hidden id is)
	members map[types.JID]time.Time
	// the history so far, for the log
	historyChats, historyMessages int
	// the watchdog's (watch): since when a paired session is seen not connected (zero: it is), and
	// when another connection of this device last replaced it (a second bridge: it backs off)
	down, replaced time.Time
}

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

func main() {
	secret := env("PIGEON_WHATSAPP_BRIDGE_SECRET", "")
	if len(secret) < 16 {
		log.Fatal("PIGEON_WHATSAPP_BRIDGE_SECRET is required (16 characters at least)")
	}
	// how it shows on the phone (Linked devices): "Pigeon", a desktop
	store.SetOSInfo(env("WHATSAPP_DEVICE_NAME", "Pigeon"), [3]uint32{1, 0, 0})
	store.DeviceProps.PlatformType = waCompanionReg.DeviceProps_DESKTOP.Enum()
	// the history the phone sends when it links a device (read at pairing only: a change needs
	// the QR code scanned again): the full one, as WhatsApp Desktop asks, back this many days
	historyDays := envInt("WHATSAPP_HISTORY_DAYS", 365)
	if env("WHATSAPP_FULL_SYNC", "1") == "1" {
		store.DeviceProps.RequireFullSync = proto.Bool(true)
		store.DeviceProps.HistorySyncConfig.FullSyncDaysLimit = proto.Uint32(uint32(historyDays))
	}
	dataDir := env("WHATSAPP_DATA", "/data")
	db, err := sql.Open("sqlite", "file:"+dataDir+"/whatsapp.db?_pragma=foreign_keys(1)&_pragma=busy_timeout(5000)&_pragma=journal_mode(WAL)")
	if err != nil {
		log.Fatalf("session database: %v", err)
	}
	db.SetMaxOpenConns(1)
	wlog := waLog.Stdout("whatsmeow", env("WHATSAPP_LOG_LEVEL", "WARN"), false)
	container := sqlstore.NewWithDB(db, "sqlite", wlog.Sub("store"))
	if err := container.Upgrade(context.Background()); err != nil {
		log.Fatalf("session database: %v", err)
	}
	// whose each device is
	if _, err := db.Exec(`CREATE TABLE IF NOT EXISTS pigeon_sessions (user_id TEXT PRIMARY KEY, jid TEXT NOT NULL)`); err != nil {
		log.Fatalf("session database: %v", err)
	}
	b := &bridge{
		secret:         secret,
		webhook:        env("PIGEON_WEBHOOK_URL", "http://rust:8080/pigeon/webhooks/whatsapp"),
		historyDays:    historyDays,
		historyPerChat: envInt("WHATSAPP_HISTORY_PER_CHAT", 0),
		db:             db,
		store:          container,
		log:            wlog,
		sessions:       map[string]*session{},
		out:            make(chan []byte, 1000),
	}
	go b.deliver()
	if err := b.resume(); err != nil {
		log.Fatalf("sessions: %v", err)
	}
	go b.watch()

	mux := http.NewServeMux()
	mux.HandleFunc("GET /health", func(w http.ResponseWriter, _ *http.Request) { w.Write([]byte("ok")) })
	mux.HandleFunc("GET /u/{user}/status", b.auth((*session).status))
	mux.HandleFunc("GET /u/{user}/pair", b.auth((*session).pair))
	mux.HandleFunc("POST /u/{user}/send", b.auth((*session).send))
	mux.HandleFunc("POST /u/{user}/send-file", b.auth((*session).sendFile))
	mux.HandleFunc("POST /u/{user}/send-location", b.auth((*session).sendLocation))
	mux.HandleFunc("POST /u/{user}/typing", b.auth((*session).typing))
	mux.HandleFunc("POST /u/{user}/read", b.auth((*session).read))
	mux.HandleFunc("POST /u/{user}/react", b.auth((*session).react))
	mux.HandleFunc("POST /u/{user}/logout", b.auth((*session).logout))
	mux.HandleFunc("GET /u/{user}/contacts", b.auth((*session).contacts))
	mux.HandleFunc("POST /u/{user}/media", b.auth((*session).media))
	mux.HandleFunc("GET /u/{user}/avatar", b.auth((*session).avatar))
	addr := env("WHATSAPP_BIND", ":8080")
	log.Printf("listening on %s, events to %s", addr, b.webhook)
	log.Fatal(http.ListenAndServe(addr, mux))
}

// ── the sessions ─────────────────────────────────────────────────────────

// resume: every paired session, connected again.
func (b *bridge) resume() error {
	rows, err := b.db.Query(`SELECT user_id, jid FROM pigeon_sessions`)
	if err != nil {
		return err
	}
	type pair struct{ user, jid string }
	var paired []pair
	for rows.Next() {
		var p pair
		if err := rows.Scan(&p.user, &p.jid); err != nil {
			rows.Close()
			return err
		}
		paired = append(paired, p)
	}
	rows.Close()
	for _, p := range paired {
		jid, err := types.ParseJID(p.jid)
		if err != nil {
			log.Printf("session of %s: %v", p.user, err)
			continue
		}
		device, err := b.store.GetDevice(context.Background(), jid)
		if err != nil || device == nil {
			log.Printf("session of %s: its device is gone, pair again", p.user)
			b.forget(p.user)
			continue
		}
		s := b.newSession(p.user, device)
		if err := s.client().Connect(); err != nil {
			log.Printf("session of %s: connect: %v (whatsmeow retries)", p.user, err)
		}
	}
	log.Printf("%d session(s) resumed", len(paired))
	return nil
}

// How often the watchdog looks, how long a paired session may stay disconnected before it's
// connected again (whatsmeow's own reconnect goes first), and how long it backs off after another
// connection of the same device replaced it.
const (
	watchEvery   = 30 * time.Second
	downFor      = 60 * time.Second
	replacedWait = 5 * time.Minute
)

// watch: every paired session that has been disconnected a while is connected again. whatsmeow
// reconnects by itself when WhatsApp drops a connection, but not when it drops while the
// connection is still being set up (after a restart: "Received stream end frame", then nothing),
// and then the session stays off until the bridge restarts. An unpaired one (pairing, logged
// out) is left alone.
func (b *bridge) watch() {
	for range time.Tick(watchEvery) {
		b.mu.Lock()
		all := make([]*session, 0, len(b.sessions))
		for _, s := range b.sessions {
			all = append(all, s)
		}
		b.mu.Unlock()
		for _, s := range all {
			s.keepUp()
		}
	}
}

func (s *session) keepUp() {
	cli := s.client()
	if cli == nil || cli.Store.ID == nil {
		return
	}
	now := time.Now()
	s.mu.Lock()
	if cli.IsConnected() {
		s.down = time.Time{}
		s.mu.Unlock()
		return
	}
	if s.down.IsZero() {
		s.down = now
	}
	since, replaced := s.down, s.replaced
	s.mu.Unlock()
	if now.Sub(since) < downFor || now.Sub(replaced) < replacedWait {
		return
	}
	log.Printf("%s: not connected for %s: connecting again", s.user, now.Sub(since).Round(time.Second))
	err := cli.Connect()
	if err != nil && !errors.Is(err, whatsmeow.ErrAlreadyConnected) {
		log.Printf("%s: connect: %v (tried again in %s)", s.user, err, downFor)
	}
	// the next try a while from now, whatever this one did
	s.mu.Lock()
	s.down = now
	s.mu.Unlock()
}

// session: the user's, made (unpaired) on first use.
func (b *bridge) session(user string) *session {
	b.mu.Lock()
	s, ok := b.sessions[user]
	b.mu.Unlock()
	if ok {
		return s
	}
	return b.newSession(user, b.store.NewDevice())
}

func (b *bridge) newSession(user string, device *store.Device) *session {
	s := &session{b: b, user: user, groups: map[types.JID]string{}, origins: map[types.MessageID]origin{}, members: map[types.JID]time.Time{}}
	s.setDevice(device)
	b.mu.Lock()
	defer b.mu.Unlock()
	if old, ok := b.sessions[user]; ok {
		return old
	}
	b.sessions[user] = s
	return s
}

// remember: the user's device, once paired.
func (b *bridge) remember(user string, jid types.JID) {
	if _, err := b.db.Exec(`INSERT INTO pigeon_sessions (user_id, jid) VALUES (?, ?) ON CONFLICT (user_id) DO UPDATE SET jid = excluded.jid`, user, jid.String()); err != nil {
		log.Printf("session of %s: %v", user, err)
	}
}

func (b *bridge) forget(user string) {
	if _, err := b.db.Exec(`DELETE FROM pigeon_sessions WHERE user_id = ?`, user); err != nil {
		log.Printf("session of %s: %v", user, err)
	}
}

func (s *session) client() *whatsmeow.Client {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.cli
}

func (s *session) setDevice(device *store.Device) {
	cli := whatsmeow.NewClient(device, s.b.log.Sub("client"))
	cli.AddEventHandler(s.onEvent)
	s.mu.Lock()
	s.cli = cli
	s.mu.Unlock()
}

func (s *session) onEvent(evt any) {
	ctx := context.Background()
	switch e := evt.(type) {
	case *events.PairSuccess:
		s.b.remember(s.user, e.ID)
	case *events.Connected:
		cli := s.client()
		log.Printf("%s: connected as %s", s.user, cli.Store.ID)
		s.b.remember(s.user, *cli.Store.ID)
		// offline: their phone keeps its notifications (also tells WhatsApp their name)
		if err := cli.SendPresence(ctx, types.PresenceUnavailable); err != nil && !errors.Is(err, whatsmeow.ErrNoPushName) {
			log.Printf("%s: presence: %v", s.user, err)
		}
		s.emit(map[string]any{"type": "connected", "phone": phone(*cli.Store.ID), "name": cli.Store.PushName})
	case *events.PushNameSetting:
		_ = s.client().SendPresence(ctx, types.PresenceUnavailable)
	case *events.LoggedOut:
		log.Printf("%s: logged out (%v): pair again", s.user, e.Reason)
		s.emit(map[string]any{"type": "logged_out", "reason": e.Reason.String()})
		s.b.forget(s.user)
		s.setDevice(s.b.store.NewDevice())
	case *events.Disconnected:
		log.Printf("%s: disconnected (whatsmeow reconnects, else the watchdog)", s.user)
	case *events.StreamReplaced:
		// another connection of this device (a second bridge): the watchdog waits before taking it back
		log.Printf("%s: replaced by another connection of this device", s.user)
		s.mu.Lock()
		s.replaced = time.Now()
		s.mu.Unlock()
	case *events.TemporaryBan:
		log.Printf("%s: WhatsApp banned this number for a while: %v", s.user, e)
		s.emit(map[string]any{"type": "temporary_ban", "reason": e.String()})
	case *events.Message:
		if r := s.reaction(ctx, e); r != nil {
			s.emit(map[string]any{"type": "reaction", "reaction": r})
			return
		}
		if m := s.message(ctx, e); m != nil {
			if !e.Info.IsFromMe {
				s.received(e)
			}
			s.emit(map[string]any{"type": "message", "message": m})
		}
	case *events.HistorySync:
		s.history(ctx, e)
	case *events.ChatPresence:
		if e.IsFromMe {
			return
		}
		s.emit(map[string]any{"type": "typing", "chat": s.chatOf(ctx, &e.MessageSource).String(), "state": string(e.State)})
	}
}

// ── what goes to the vault ───────────────────────────────────────────────

type message struct {
	ID         string    `json:"id"`
	Chat       string    `json:"chat"`
	ChatName   string    `json:"chat_name,omitempty"`
	Group      bool      `json:"group"`
	FromMe     bool      `json:"from_me"`
	Sender     string    `json:"sender"`
	SenderName string    `json:"sender_name,omitempty"`
	Text       string    `json:"text"`
	At         int64     `json:"at"`
	Kinds      []string  `json:"kinds,omitempty"`
	Files      []file    `json:"files,omitempty"`
	Mentions   []mention `json:"mentions,omitempty"`
	Quoted     *quoted   `json:"quoted,omitempty"`
}

// quoted: the message a message answers (a reply), as WhatsApp carries it along: its id as
// `message` gives it (none when it is from somewhere else: a status, a group answered in
// private), who wrote it, and what it said.
type quoted struct {
	ID     string   `json:"id,omitempty"`
	FromMe bool     `json:"from_me"`
	Sender string   `json:"sender,omitempty"` // "+<number>" (or a JID)
	Text   string   `json:"text,omitempty"`
	Kinds  []string `json:"kinds,omitempty"`
}

// mention: someone tagged in a message. The text has "@<ID>" where they are: WhatsApp's own id
// for them, their number or a hidden id (LID) that says nothing to a reader. Phone and Name are
// who that is, as far as WhatsApp has told; Me: the user themselves.
type mention struct {
	ID    string `json:"id"`
	Phone string `json:"phone,omitempty"` // "+<number>"
	Name  string `json:"name,omitempty"`
	Me    bool   `json:"me,omitempty"`
}

// file: a photo, video, voice note, document or sticker on a message: what it is, the tiny
// preview WhatsApp sends with it, and what POST /u/{user}/media needs to fetch it (WhatsApp keeps
// it for some weeks).
type file struct {
	Kind      string `json:"kind"` // image, video, voice, audio, document, sticker
	Mime      string `json:"mime,omitempty"`
	Name      string `json:"name,omitempty"`
	Size      uint64 `json:"size,omitempty"`
	Seconds   uint32 `json:"seconds,omitempty"`
	Width     uint32 `json:"width,omitempty"`
	Height    uint32 `json:"height,omitempty"`
	Thumb     []byte `json:"thumb,omitempty"` // a small JPEG
	Path      string `json:"direct_path"`
	MediaKey  []byte `json:"media_key"`
	EncSHA256 []byte `json:"enc_sha256"`
	SHA256    []byte `json:"sha256"`
	MediaType string `json:"media_type"`
}

// fileOf: a downloadable part of a message as a file.
func fileOf(kind string, m whatsmeow.DownloadableMessage, mime, name string, size uint64) file {
	return file{
		Kind: kind, Mime: mime, Name: name, Size: size,
		Path: m.GetDirectPath(), MediaKey: m.GetMediaKey(), EncSHA256: m.GetFileEncSHA256(), SHA256: m.GetFileSHA256(),
		MediaType: string(whatsmeow.GetMediaType(m)),
	}
}

// reaction: an emoji put on a message, or taken off (Emoji ""). Target is the message's id as
// `message` gives it ("<chat>/<WhatsApp's id>").
type reaction struct {
	Target string `json:"target"`
	Chat   string `json:"chat"`
	FromMe bool   `json:"from_me"`
	Sender string `json:"sender"`
	Name   string `json:"sender_name,omitempty"`
	Emoji  string `json:"emoji"`
	At     int64  `json:"at"`
}

func (s *session) reaction(ctx context.Context, e *events.Message) *reaction {
	r := e.Message.GetReactionMessage()
	if r == nil || skipped(e.Info.Chat) || r.GetKey().GetID() == "" {
		return nil
	}
	chat := s.chatOf(ctx, &e.Info.MessageSource)
	at := r.GetSenderTimestampMS()
	if at == 0 {
		at = e.Info.Timestamp.UnixMilli()
	}
	out := &reaction{
		Target: chat.String() + "/" + r.GetKey().GetID(),
		Chat:   chat.String(),
		FromMe: e.Info.IsFromMe,
		Sender: phone(s.senderOf(ctx, &e.Info.MessageSource)),
		Emoji:  r.GetText(),
		At:     at,
	}
	if !e.Info.IsFromMe {
		out.Name = s.name(ctx, s.senderOf(ctx, &e.Info.MessageSource), e.Info.PushName)
	}
	return out
}

// pn: a hidden user id (LID) as the phone number's JID when WhatsApp has told which.
func (s *session) pn(ctx context.Context, j types.JID) types.JID {
	j = j.ToNonAD()
	if j.Server == types.HiddenUserServer {
		if p, err := s.client().Store.LIDs.GetPNForLID(ctx, j); err == nil && !p.IsEmpty() {
			return p.ToNonAD()
		}
	}
	return j
}

// chatOf: the chat as Pigeon keys it, a one-to-one chat by the other person's phone number.
func (s *session) chatOf(ctx context.Context, src *types.MessageSource) types.JID {
	c := src.Chat.ToNonAD()
	if c.Server != types.HiddenUserServer {
		return c
	}
	if !src.IsFromMe && src.SenderAlt.Server == types.DefaultUserServer {
		return src.SenderAlt.ToNonAD()
	}
	if src.IsFromMe && src.RecipientAlt.Server == types.DefaultUserServer {
		return src.RecipientAlt.ToNonAD()
	}
	return s.pn(ctx, c)
}

func (s *session) senderOf(ctx context.Context, src *types.MessageSource) types.JID {
	if src.Sender.Server == types.HiddenUserServer && src.SenderAlt.Server == types.DefaultUserServer {
		return src.SenderAlt.ToNonAD()
	}
	return s.pn(ctx, src.Sender)
}

// phone: "+<number>" for a phone number's JID, else the JID.
func phone(j types.JID) string {
	if j.Server == types.DefaultUserServer {
		return "+" + j.User
	}
	return j.ToNonAD().String()
}

// name: how the user saved them, else the name they gave themselves.
func (s *session) name(ctx context.Context, j types.JID, pushName string) string {
	if c, err := s.client().Store.Contacts.GetContact(ctx, j); err == nil && c.Found {
		for _, n := range []string{c.FullName, c.FirstName, c.BusinessName, c.PushName} {
			if strings.TrimSpace(n) != "" {
				return n
			}
		}
	}
	return pushName
}

func (s *session) groupName(ctx context.Context, j types.JID) string {
	s.mu.Lock()
	n, ok := s.groups[j]
	s.mu.Unlock()
	if ok {
		return n
	}
	if info, err := s.client().GetGroupInfo(ctx, j); err == nil {
		n = info.Name
		s.mu.Lock()
		s.groups[j] = n
		s.members[j] = time.Now()
		s.mu.Unlock()
	}
	return n
}

// skipped: statuses, channels, broadcast lists.
func skipped(chat types.JID) bool {
	return chat.Server == types.BroadcastServer || chat.Server == types.NewsletterServer || chat == types.StatusBroadcastJID
}

func (s *session) message(ctx context.Context, e *events.Message) *message {
	if skipped(e.Info.Chat) {
		return nil
	}
	text, kinds, files := content(e.Message)
	if text == "" && len(kinds) == 0 {
		return nil // reactions, edits, deletions, receipts of polls: not messages
	}
	chat := s.chatOf(ctx, &e.Info.MessageSource)
	sender := s.senderOf(ctx, &e.Info.MessageSource)
	m := &message{
		ID:     chat.String() + "/" + e.Info.ID,
		Chat:   chat.String(),
		Group:  e.Info.IsGroup,
		FromMe: e.Info.IsFromMe,
		Sender: phone(sender),
		Text:   text,
		At:     e.Info.Timestamp.UnixMilli(),
		Kinds:  kinds,
		Files:  files,
	}
	if !e.Info.IsFromMe {
		m.SenderName = s.name(ctx, sender, e.Info.PushName)
	}
	switch {
	case e.Info.IsGroup:
		m.ChatName = s.groupName(ctx, chat)
	case e.Info.IsFromMe:
		m.ChatName = s.name(ctx, chat, "")
	default:
		m.ChatName = m.SenderName
	}
	m.Mentions = s.mentions(ctx, chat, e.Info.IsGroup, e.Message)
	m.Quoted = s.quoted(ctx, chat, e.Message)
	return m
}

// contexts: where a message says what it tags and what it answers: on a text, or on a file.
func contexts(msg *waE2E.Message) []*waE2E.ContextInfo {
	return []*waE2E.ContextInfo{
		msg.GetExtendedTextMessage().GetContextInfo(),
		msg.GetImageMessage().GetContextInfo(),
		msg.GetVideoMessage().GetContextInfo(),
		msg.GetAudioMessage().GetContextInfo(),
		msg.GetDocumentMessage().GetContextInfo(),
		msg.GetStickerMessage().GetContextInfo(),
	}
}

// quoted: the message this one answers, none when it answers none.
func (s *session) quoted(ctx context.Context, chat types.JID, msg *waE2E.Message) *quoted {
	for _, c := range contexts(msg) {
		if c.GetStanzaID() == "" {
			continue
		}
		q := &quoted{}
		q.Text, q.Kinds, _ = content(c.GetQuotedMessage())
		if c.GetRemoteJID() == "" {
			q.ID = chat.String() + "/" + c.GetStanzaID()
		}
		if j, err := types.ParseJID(c.GetParticipant()); err == nil && j.User != "" {
			cli := s.client()
			me, myLID := cli.Store.GetJID().ToNonAD(), cli.Store.GetLID().ToNonAD()
			p := s.pn(ctx, j)
			q.FromMe = (!me.IsEmpty() && p == me) || (!myLID.IsEmpty() && j.ToNonAD() == myLID)
			q.Sender = phone(p)
		}
		return q
	}
	return nil
}

// How often a group's members are asked for again, for a tag nobody can be put to.
const membersEvery = 10 * time.Minute

// mentions: who a message tags, each with their number and name when WhatsApp has told them. A
// hidden id nobody knows yet is usually a member of the group: its members say who (kept by
// whatsmeow as it reads them).
func (s *session) mentions(ctx context.Context, chat types.JID, group bool, msg *waE2E.Message) []mention {
	ids := mentioned(msg)
	if len(ids) == 0 {
		return nil
	}
	cli := s.client()
	me, myLID := cli.Store.GetJID().ToNonAD(), cli.Store.GetLID().ToNonAD()
	var out []mention
	for _, id := range ids {
		j, err := types.ParseJID(id)
		if err != nil || j.User == "" {
			continue
		}
		j = j.ToNonAD()
		p := s.pn(ctx, j)
		if p.Server == types.HiddenUserServer && group && s.learnMembers(ctx, chat) {
			p = s.pn(ctx, j)
		}
		m := mention{ID: j.User}
		if p.Server == types.DefaultUserServer {
			m.Phone = phone(p)
		}
		if (!me.IsEmpty() && p == me) || (!myLID.IsEmpty() && j == myLID) {
			m.Me = true
		} else if m.Name = s.name(ctx, p, ""); m.Name == "" && p != j {
			m.Name = s.name(ctx, j, "")
		}
		out = append(out, m)
	}
	return out
}

// mentioned: the ids a message tags, as WhatsApp writes them ("<number>@s.whatsapp.net",
// "<hidden id>@lid"): on a text, or on a photo's, a video's or a document's caption.
func mentioned(msg *waE2E.Message) []string {
	for _, c := range contexts(msg) {
		if ids := c.GetMentionedJID(); len(ids) > 0 {
			return ids
		}
	}
	return nil
}

// learnMembers: asks WhatsApp for a group's members (whatsmeow keeps which number each hidden
// id is), no more often than membersEvery. False: asked too recently, or it failed.
func (s *session) learnMembers(ctx context.Context, group types.JID) bool {
	s.mu.Lock()
	recent := time.Since(s.members[group]) < membersEvery
	if !recent {
		s.members[group] = time.Now()
	}
	s.mu.Unlock()
	if recent {
		return false
	}
	_, err := s.client().GetGroupInfo(ctx, group)
	return err == nil
}

// content: a message's text, what's attached to it (in words), and its files.
func content(msg *waE2E.Message) (string, []string, []file) {
	if msg == nil {
		return "", nil, nil
	}
	var kinds []string
	var files []file
	text := msg.GetConversation()
	if t := msg.GetExtendedTextMessage().GetText(); t != "" {
		text = t
	}
	if m := msg.GetImageMessage(); m != nil {
		kinds, text = append(kinds, "image"), m.GetCaption()
		f := fileOf("image", m, m.GetMimetype(), "", m.GetFileLength())
		f.Width, f.Height, f.Thumb = m.GetWidth(), m.GetHeight(), m.GetJPEGThumbnail()
		files = append(files, f)
	}
	if m := msg.GetVideoMessage(); m != nil {
		kinds, text = append(kinds, "video"), m.GetCaption()
		f := fileOf("video", m, m.GetMimetype(), "", m.GetFileLength())
		f.Width, f.Height, f.Seconds, f.Thumb = m.GetWidth(), m.GetHeight(), m.GetSeconds(), m.GetJPEGThumbnail()
		files = append(files, f)
	}
	if m := msg.GetAudioMessage(); m != nil {
		kinds = append(kinds, map[bool]string{true: "voice message", false: "audio"}[m.GetPTT()])
		f := fileOf(map[bool]string{true: "voice", false: "audio"}[m.GetPTT()], m, m.GetMimetype(), "", m.GetFileLength())
		f.Seconds = m.GetSeconds()
		files = append(files, f)
	}
	if m := msg.GetDocumentMessage(); m != nil {
		kinds, text = append(kinds, "document: "+m.GetFileName()), m.GetCaption()
		f := fileOf("document", m, m.GetMimetype(), m.GetFileName(), m.GetFileLength())
		f.Thumb = m.GetJPEGThumbnail()
		files = append(files, f)
	}
	if m := msg.GetStickerMessage(); m != nil {
		kinds = append(kinds, "sticker")
		f := fileOf("sticker", m, m.GetMimetype(), "", m.GetFileLength())
		f.Width, f.Height = m.GetWidth(), m.GetHeight()
		files = append(files, f)
	}
	if m := msg.GetLocationMessage(); m != nil {
		kinds = append(kinds, fmt.Sprintf("location: %s %.5f,%.5f", m.GetName(), m.GetDegreesLatitude(), m.GetDegreesLongitude()))
	}
	if m := msg.GetLiveLocationMessage(); m != nil {
		kinds = append(kinds, fmt.Sprintf("live location: %.5f,%.5f", m.GetDegreesLatitude(), m.GetDegreesLongitude()))
	}
	if m := msg.GetContactMessage(); m != nil {
		kinds = append(kinds, "contact: "+m.GetDisplayName())
	}
	for _, p := range []*waE2E.PollCreationMessage{msg.GetPollCreationMessage(), msg.GetPollCreationMessageV3()} {
		if p != nil {
			kinds = append(kinds, "poll: "+p.GetName())
		}
	}
	return strings.TrimSpace(text), kinds, files
}

// history: what WhatsApp sends after pairing, in chunks over minutes (a full sync can be a year of
// chats), to the vault as history (stored, never answered). Batches stay under the vault's body
// limit, and wait for it rather than being dropped.
func (s *session) history(ctx context.Context, e *events.HistorySync) {
	since := time.Now().AddDate(0, 0, -s.b.historyDays)
	var batch []*message
	size := 0
	flush := func() {
		if len(batch) > 0 {
			s.emitWait(map[string]any{"type": "history", "messages": batch})
			batch, size = nil, 0
		}
	}
	chats, kept := 0, 0
	for _, conv := range e.Data.GetConversations() {
		chat, err := types.ParseJID(conv.GetID())
		if err != nil || skipped(chat) {
			continue
		}
		chats++
		n := 0
		for _, hm := range conv.GetMessages() {
			if s.b.historyPerChat > 0 && n >= s.b.historyPerChat {
				break
			}
			evt, err := s.client().ParseWebMessage(chat, hm.GetMessage())
			if err != nil || evt.Info.Timestamp.Before(since) {
				continue
			}
			if m := s.message(ctx, evt); m != nil {
				if m.ChatName == "" {
					m.ChatName = conv.GetName()
				}
				batch, n = append(batch, m), n+1
				size += len(m.Text) + len(m.ChatName) + len(m.SenderName) + 300
				for _, f := range m.Files {
					size += len(f.Thumb)*4/3 + 400
				}
				if len(batch) >= 500 || size >= 600_000 {
					flush()
				}
			}
		}
		kept += n
	}
	flush()
	s.mu.Lock()
	s.historyChats += chats
	s.historyMessages += kept
	total := s.historyMessages
	s.mu.Unlock()
	log.Printf("%s: history %s chunk %d, progress %d%%: %d chats, %d messages kept (%d so far)",
		s.user, e.Data.GetSyncType(), e.Data.GetChunkOrder(), e.Data.GetProgress(), chats, kept, total)
}

// event: what goes to the vault, the user's.
func (s *session) event(v map[string]any) []byte {
	v["user"] = s.user
	body, err := json.Marshal(v)
	if err != nil {
		log.Printf("event: %v", err)
		return nil
	}
	return body
}

// emitWait: an event that mustn't be lost (history): it waits for room instead of being dropped.
func (s *session) emitWait(v map[string]any) {
	if body := s.event(v); body != nil {
		s.b.out <- body
	}
}

func (s *session) emit(v map[string]any) {
	body := s.event(v)
	if body == nil {
		return
	}
	select {
	case s.b.out <- body:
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
		// until the vault takes it (a deploy restarts it): backoff up to a minute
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

// auth: the shared secret, then the path's user's session.
func (b *bridge) auth(h func(*session, http.ResponseWriter, *http.Request)) http.HandlerFunc {
	want := []byte("Bearer " + b.secret)
	return func(w http.ResponseWriter, r *http.Request) {
		if subtle.ConstantTimeCompare([]byte(r.Header.Get("authorization")), want) != 1 {
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		user := strings.TrimSpace(r.PathValue("user"))
		if user == "" {
			http.Error(w, "no user", http.StatusBadRequest)
			return
		}
		h(b.session(user), w, r)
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

func (s *session) state() map[string]any {
	cli := s.client()
	s.mu.Lock()
	pairing := s.pairing
	s.mu.Unlock()
	switch {
	case cli.Store.ID != nil && cli.IsLoggedIn():
		return map[string]any{"state": "connected", "phone": phone(*cli.Store.ID), "name": cli.Store.PushName}
	case cli.Store.ID != nil:
		return map[string]any{"state": "disconnected", "phone": phone(*cli.Store.ID), "name": cli.Store.PushName}
	case pairing:
		return map[string]any{"state": "pairing"}
	default:
		return map[string]any{"state": "not_paired"}
	}
}

func (s *session) status(w http.ResponseWriter, _ *http.Request) {
	reply(w, http.StatusOK, s.state())
}

// contacts: the user's WhatsApp address book, as the phone shares it with linked devices:
// each person by phone number, with how the user saved them (name), the name they gave
// themselves (push) and a business's name.
func (s *session) contacts(w http.ResponseWriter, r *http.Request) {
	cli := s.client()
	if cli.Store.ID == nil {
		fail(w, http.StatusConflict, fmt.Errorf("not linked"))
		return
	}
	all, err := cli.Store.Contacts.GetAllContacts(r.Context())
	if err != nil {
		fail(w, http.StatusInternalServerError, err)
		return
	}
	type entry struct {
		Phone    string `json:"phone"`
		Name     string `json:"name,omitempty"`
		Push     string `json:"push,omitempty"`
		Business string `json:"business,omitempty"`
	}
	out := []entry{}
	for j, c := range all {
		j = s.pn(r.Context(), j)
		if j.Server != types.DefaultUserServer {
			continue
		}
		name := strings.TrimSpace(c.FullName)
		if name == "" {
			name = strings.TrimSpace(c.FirstName)
		}
		out = append(out, entry{Phone: phone(j), Name: name, Push: strings.TrimSpace(c.PushName), Business: strings.TrimSpace(c.BusinessName)})
	}
	reply(w, http.StatusOK, map[string]any{"contacts": out})
}

// pair: the current QR code (as a PNG, base64), starting the pairing if it isn't running.
func (s *session) pair(w http.ResponseWriter, _ *http.Request) {
	cli := s.client()
	if cli.Store.ID != nil {
		reply(w, http.StatusOK, s.state())
		return
	}
	s.mu.Lock()
	start := !s.pairing
	if start {
		s.pairing, s.qr = true, ""
	}
	qr := s.qr
	s.mu.Unlock()
	if start {
		if err := s.startPairing(cli); err != nil {
			s.mu.Lock()
			s.pairing = false
			s.mu.Unlock()
			fail(w, http.StatusBadGateway, err)
			return
		}
	}
	if qr == "" {
		reply(w, http.StatusOK, map[string]any{"state": "pairing"})
		return
	}
	png, err := qrcode.Encode(qr, qrcode.Medium, 320)
	if err != nil {
		fail(w, http.StatusInternalServerError, err)
		return
	}
	reply(w, http.StatusOK, map[string]any{"state": "pairing", "qr_png": base64.StdEncoding.EncodeToString(png)})
}

func (s *session) startPairing(cli *whatsmeow.Client) error {
	if cli.IsConnected() {
		cli.Disconnect()
	}
	ch, err := cli.GetQRChannel(context.Background())
	if err != nil {
		return err
	}
	if err := cli.Connect(); err != nil {
		return err
	}
	go func() {
		for item := range ch {
			s.mu.Lock()
			if item.Event == "code" {
				s.qr = item.Code
				s.mu.Unlock()
				continue
			}
			s.pairing, s.qr = false, ""
			s.mu.Unlock()
			log.Printf("%s: pairing: %s", s.user, item.Event)
			if item.Event != "success" {
				cli.Disconnect() // the next /pair starts again
			}
		}
	}()
	return nil
}

func (s *session) loggedIn(w http.ResponseWriter) *whatsmeow.Client {
	cli := s.client()
	if cli.Store.ID == nil || !cli.IsLoggedIn() {
		fail(w, http.StatusServiceUnavailable, errors.New("WhatsApp isn't connected: pair it in the Inbox's settings"))
		return nil
	}
	return cli
}

// goOnline for a while: "typing…" is only shown, and their typing only told, while online.
func (s *session) goOnline(ctx context.Context, cli *whatsmeow.Client) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.online != nil {
		s.online.Reset(onlineFor)
		return
	}
	if err := cli.SendPresence(ctx, types.PresenceAvailable); err != nil {
		log.Printf("%s: presence: %v", s.user, err)
		return
	}
	s.online = time.AfterFunc(onlineFor, func() {
		s.mu.Lock()
		s.online = nil
		s.mu.Unlock()
		_ = cli.SendPresence(context.Background(), types.PresenceUnavailable)
	})
}

type sendReq struct {
	Chat  string   `json:"chat"`
	Text  string   `json:"text"`
	On    bool     `json:"on"`
	Lat   *float64 `json:"lat"`
	Lon   *float64 `json:"lon"`
	Reply *replyTo `json:"reply"`
}

// replyTo: the message a sent one answers. Message: its id as `message` gave it
// ("<chat>/<WhatsApp's id>"); from_me: the user's own; sender: who wrote it ("+<number>" or a
// JID), for a group's. What it said, for the quote the other side draws: its text (a file's
// caption), and for a file its kind (image, video, voice, audio, document, sticker) and, a
// document's, its name.
type replyTo struct {
	Message string `json:"message"`
	FromMe  bool   `json:"from_me"`
	Sender  string `json:"sender"`
	Text    string `json:"text"`
	Kind    string `json:"kind"`
	Name    string `json:"name"`
}

// answering: what makes a sent message a reply to another (none: it answers none).
func (s *session) answering(cli *whatsmeow.Client, chat types.JID, to *replyTo) (*waE2E.ContextInfo, error) {
	if to == nil {
		return nil, nil
	}
	id := types.MessageID(to.Message[strings.LastIndex(to.Message, "/")+1:])
	if id == "" {
		return nil, errors.New("reply: message is empty")
	}
	who := cli.Store.ID.ToNonAD()
	if !to.FromMe {
		_, who = s.source(chat, id, to.Sender)
	}
	var said waE2E.Message
	switch to.Kind {
	case "image":
		said.ImageMessage = &waE2E.ImageMessage{Caption: optional(to.Text)}
	case "video":
		said.VideoMessage = &waE2E.VideoMessage{Caption: optional(to.Text)}
	case "voice", "audio":
		said.AudioMessage = &waE2E.AudioMessage{PTT: proto.Bool(to.Kind == "voice")}
	case "document":
		said.DocumentMessage = &waE2E.DocumentMessage{Caption: optional(to.Text), FileName: optional(to.Name), Title: optional(to.Name)}
	case "sticker":
		said.StickerMessage = &waE2E.StickerMessage{}
	default:
		said.Conversation = proto.String(to.Text)
	}
	return &waE2E.ContextInfo{StanzaID: proto.String(string(id)), Participant: proto.String(who.String()), QuotedMessage: &said}, nil
}

func readReq(w http.ResponseWriter, r *http.Request) (*sendReq, types.JID, bool) {
	var req sendReq
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&req); err != nil {
		fail(w, http.StatusBadRequest, err)
		return nil, types.JID{}, false
	}
	jid, err := types.ParseJID(req.Chat)
	if err != nil || jid.User == "" {
		fail(w, http.StatusBadRequest, fmt.Errorf("chat: a WhatsApp JID, not %q", req.Chat))
		return nil, types.JID{}, false
	}
	return &req, jid, true
}

func (s *session) send(w http.ResponseWriter, r *http.Request) {
	req, jid, ok := readReq(w, r)
	if !ok {
		return
	}
	if strings.TrimSpace(req.Text) == "" {
		fail(w, http.StatusBadRequest, errors.New("text is empty"))
		return
	}
	cli := s.loggedIn(w)
	if cli == nil {
		return
	}
	msg := &waE2E.Message{Conversation: proto.String(req.Text)}
	answers, err := s.answering(cli, jid, req.Reply)
	if err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	if answers != nil {
		msg = &waE2E.Message{ExtendedTextMessage: &waE2E.ExtendedTextMessage{Text: proto.String(req.Text), ContextInfo: answers}}
	}
	resp, err := cli.SendMessage(r.Context(), jid, msg)
	if err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	s.goOnline(r.Context(), cli)
	reply(w, http.StatusOK, map[string]any{"id": jid.String() + "/" + resp.ID, "at": resp.Timestamp.UnixMilli()})
}

// sendLocation: a place as WhatsApp's own pin (what "send your current location" sends).
func (s *session) sendLocation(w http.ResponseWriter, r *http.Request) {
	req, jid, ok := readReq(w, r)
	if !ok {
		return
	}
	if req.Lat == nil || req.Lon == nil || math.Abs(*req.Lat) > 90 || math.Abs(*req.Lon) > 180 {
		fail(w, http.StatusBadRequest, errors.New("lat and lon: a place on Earth"))
		return
	}
	cli := s.loggedIn(w)
	if cli == nil {
		return
	}
	resp, err := cli.SendMessage(r.Context(), jid, &waE2E.Message{LocationMessage: &waE2E.LocationMessage{
		DegreesLatitude:  proto.Float64(*req.Lat),
		DegreesLongitude: proto.Float64(*req.Lon),
	}})
	if err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	s.goOnline(r.Context(), cli)
	reply(w, http.StatusOK, map[string]any{"id": jid.String() + "/" + resp.ID, "at": resp.Timestamp.UnixMilli()})
}

// The largest file sent (WhatsApp takes up to 100 MB for a video, more for a document).
const maxSendFile = 100 << 20

// sendFile: a photo, video, audio or document from the user (multipart: chat, kind, mime, name,
// caption, width, height, seconds, file; reply: the message it answers, as /send's, in JSON),
// uploaded to WhatsApp and sent as its own message.
func (s *session) sendFile(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, maxSendFile+1<<20)
	if err := r.ParseMultipartForm(32 << 20); err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	defer r.MultipartForm.RemoveAll()
	jid, err := types.ParseJID(r.FormValue("chat"))
	if err != nil || jid.User == "" {
		fail(w, http.StatusBadRequest, fmt.Errorf("chat: a WhatsApp JID, not %q", r.FormValue("chat")))
		return
	}
	f, _, err := r.FormFile("file")
	if err != nil {
		fail(w, http.StatusBadRequest, fmt.Errorf("file: %w", err))
		return
	}
	data, err := io.ReadAll(f)
	f.Close()
	if err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	if len(data) == 0 {
		fail(w, http.StatusBadRequest, errors.New("the file is empty"))
		return
	}
	kind, mime, caption := r.FormValue("kind"), r.FormValue("mime"), r.FormValue("caption")
	if mime == "" {
		mime = http.DetectContentType(data)
	}
	num := func(k string) uint32 { n, _ := strconv.ParseUint(r.FormValue(k), 10, 32); return uint32(n) }
	cli := s.loggedIn(w)
	if cli == nil {
		return
	}
	var to *replyTo
	if v := r.FormValue("reply"); v != "" {
		if err := json.Unmarshal([]byte(v), &to); err != nil {
			fail(w, http.StatusBadRequest, fmt.Errorf("reply: %w", err))
			return
		}
	}
	answers, err := s.answering(cli, jid, to)
	if err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	mediaType := map[string]whatsmeow.MediaType{"image": whatsmeow.MediaImage, "video": whatsmeow.MediaVideo, "audio": whatsmeow.MediaAudio}[kind]
	if mediaType == "" {
		kind, mediaType = "document", whatsmeow.MediaDocument
	}
	up, err := cli.Upload(r.Context(), data, mediaType)
	if err != nil {
		fail(w, http.StatusBadGateway, fmt.Errorf("uploading it to WhatsApp: %w", err))
		return
	}
	var msg waE2E.Message
	switch kind {
	case "image":
		width, height, thumb := imageInfo(data)
		if width == 0 {
			width, height = num("width"), num("height")
		}
		msg.ImageMessage = &waE2E.ImageMessage{
			Caption: optional(caption), Mimetype: proto.String(mime), URL: proto.String(up.URL), DirectPath: proto.String(up.DirectPath),
			MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256, FileSHA256: up.FileSHA256, FileLength: proto.Uint64(up.FileLength),
			Width: optionalN(width), Height: optionalN(height), JPEGThumbnail: thumb, ContextInfo: answers,
		}
	case "video":
		msg.VideoMessage = &waE2E.VideoMessage{
			Caption: optional(caption), Mimetype: proto.String(mime), URL: proto.String(up.URL), DirectPath: proto.String(up.DirectPath),
			MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256, FileSHA256: up.FileSHA256, FileLength: proto.Uint64(up.FileLength),
			Width: optionalN(num("width")), Height: optionalN(num("height")), Seconds: optionalN(num("seconds")), ContextInfo: answers,
		}
	case "audio":
		msg.AudioMessage = &waE2E.AudioMessage{
			Mimetype: proto.String(mime), URL: proto.String(up.URL), DirectPath: proto.String(up.DirectPath),
			MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256, FileSHA256: up.FileSHA256, FileLength: proto.Uint64(up.FileLength),
			Seconds: optionalN(num("seconds")), ContextInfo: answers,
		}
	default:
		name := r.FormValue("name")
		if name == "" {
			name = "file"
		}
		msg.DocumentMessage = &waE2E.DocumentMessage{
			Caption: optional(caption), FileName: proto.String(name), Title: proto.String(name), Mimetype: proto.String(mime),
			URL: proto.String(up.URL), DirectPath: proto.String(up.DirectPath),
			MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256, FileSHA256: up.FileSHA256, FileLength: proto.Uint64(up.FileLength),
			ContextInfo: answers,
		}
	}
	resp, err := cli.SendMessage(r.Context(), jid, &msg)
	if err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	s.goOnline(r.Context(), cli)
	reply(w, http.StatusOK, map[string]any{"id": jid.String() + "/" + resp.ID, "at": resp.Timestamp.UnixMilli(), "kind": kind})
}

func optional(s string) *string {
	if strings.TrimSpace(s) == "" {
		return nil
	}
	return proto.String(s)
}

func optionalN(n uint32) *uint32 {
	if n == 0 {
		return nil
	}
	return proto.Uint32(n)
}

// imageInfo: a JPEG or PNG's size and the small preview WhatsApp shows while it downloads
// (zeros and nil for what Go can't read).
func imageInfo(data []byte) (uint32, uint32, []byte) {
	img, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		return 0, 0, nil
	}
	b := img.Bounds()
	w, h := b.Dx(), b.Dy()
	if w == 0 || h == 0 {
		return 0, 0, nil
	}
	// 72 px on its long side, nearest neighbour (it's shown blurred)
	tw, th := 72, 72*h/w
	if h > w {
		tw, th = 72*w/h, 72
	}
	tw, th = max(tw, 1), max(th, 1)
	thumb := image.NewRGBA(image.Rect(0, 0, tw, th))
	for y := range th {
		for x := range tw {
			thumb.Set(x, y, img.At(b.Min.X+x*w/tw, b.Min.Y+y*h/th))
		}
	}
	var out bytes.Buffer
	if jpeg.Encode(&out, thumb, &jpeg.Options{Quality: 60}) != nil {
		return uint32(w), uint32(h), nil
	}
	return uint32(w), uint32(h), out.Bytes()
}

func (s *session) typing(w http.ResponseWriter, r *http.Request) {
	req, jid, ok := readReq(w, r)
	if !ok {
		return
	}
	cli := s.loggedIn(w)
	if cli == nil {
		return
	}
	state := types.ChatPresencePaused
	if req.On {
		state = types.ChatPresenceComposing
		s.goOnline(r.Context(), cli)
		// their typing is told while online, and only for chats subscribed to
		_ = cli.SubscribePresence(r.Context(), jid)
	}
	if err := cli.SendChatPresence(r.Context(), jid, state, types.ChatPresenceMediaText); err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	reply(w, http.StatusOK, map[string]any{"ok": true})
}

// origin: the chat and the sender of a message as WhatsApp gave them (a hidden user id, LID,
// where Pigeon knows the phone number).
type origin struct {
	chat, sender types.JID
	at           time.Time
}

// The most messages remembered for their read receipts: past it, those of more than a week go.
const maxOrigins = 20000

func (s *session) received(e *events.Message) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if len(s.origins) >= maxOrigins {
		for id, o := range s.origins {
			if time.Since(o.at) > 7*24*time.Hour {
				delete(s.origins, id)
			}
		}
		if len(s.origins) >= maxOrigins {
			s.origins = map[types.MessageID]origin{}
		}
	}
	s.origins[e.Info.ID] = origin{chat: e.Info.Chat.ToNonAD(), sender: e.Info.Sender.ToNonAD(), at: time.Now()}
}

type readReqMessage struct {
	ID     string `json:"id"`     // as Pigeon has it: "<chat>/<id>"
	Sender string `json:"sender"` // "+<number>" (or a JID)
}

// read: the messages are read: blue ticks for whoever sent them (unless the user turned read
// receipts off), and read on the user's phone. Each goes where it came from; one sent before this
// server last started, to the chat as Pigeon knows it.
func (s *session) read(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Chat     string           `json:"chat"`
		Messages []readReqMessage `json:"messages"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&req); err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	chat, err := types.ParseJID(req.Chat)
	if err != nil || chat.User == "" {
		fail(w, http.StatusBadRequest, fmt.Errorf("chat: a WhatsApp JID, not %q", req.Chat))
		return
	}
	cli := s.loggedIn(w)
	if cli == nil {
		return
	}
	// one receipt per chat and sender (WhatsApp's rule)
	type to struct{ chat, sender types.JID }
	ids := map[to][]types.MessageID{}
	s.mu.Lock()
	for _, m := range req.Messages {
		id := types.MessageID(m.ID[strings.LastIndex(m.ID, "/")+1:])
		if id == "" {
			continue
		}
		t := to{chat: chat}
		if o, ok := s.origins[id]; ok {
			t = to{o.chat, o.sender}
		} else if chat.Server == types.GroupServer {
			t.sender = jidOf(m.Sender)
		}
		ids[t] = append(ids[t], id)
	}
	s.mu.Unlock()
	n := 0
	for t, list := range ids {
		if err := cli.MarkRead(r.Context(), list, time.Now(), t.chat, t.sender); err != nil {
			fail(w, http.StatusBadGateway, err)
			return
		}
		n += len(list)
	}
	reply(w, http.StatusOK, map[string]any{"read": n})
}

// react: the user's emoji on a message ("" takes it off). message: its id as `message` gave it
// ("<chat>/<WhatsApp's id>"); from_me: the user's own; sender: who wrote it ("+<number>" or a
// JID), for a group's.
func (s *session) react(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Chat    string `json:"chat"`
		Message string `json:"message"`
		FromMe  bool   `json:"from_me"`
		Sender  string `json:"sender"`
		Emoji   string `json:"emoji"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<16)).Decode(&req); err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	chat, err := types.ParseJID(req.Chat)
	if err != nil || chat.User == "" {
		fail(w, http.StatusBadRequest, fmt.Errorf("chat: a WhatsApp JID, not %q", req.Chat))
		return
	}
	id := types.MessageID(req.Message[strings.LastIndex(req.Message, "/")+1:])
	if id == "" {
		fail(w, http.StatusBadRequest, errors.New("message is empty"))
		return
	}
	cli := s.loggedIn(w)
	if cli == nil {
		return
	}
	// who wrote it: none for the user's own (the key says from me)
	var sender types.JID
	if !req.FromMe {
		chat, sender = s.source(chat, id, req.Sender)
	}
	if _, err := cli.SendMessage(r.Context(), chat, cli.BuildReaction(chat, sender, id, req.Emoji)); err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	reply(w, http.StatusOK, map[string]any{"reacted": req.Emoji})
}

// source: the chat and the writer of a message someone else sent, as WhatsApp addresses them: as
// it came in, else the chat as Pigeon knows it and, as its writer, the chat (one to one) or the
// sender given (a group).
func (s *session) source(chat types.JID, id types.MessageID, sender string) (types.JID, types.JID) {
	s.mu.Lock()
	o, ok := s.origins[id]
	s.mu.Unlock()
	switch {
	case ok:
		return o.chat, o.sender
	case chat.Server == types.GroupServer:
		return chat, jidOf(sender)
	}
	return chat, chat
}

// jidOf: "+<number>" as its JID, else the JID it is.
func jidOf(p string) types.JID {
	if n, ok := strings.CutPrefix(p, "+"); ok {
		return types.NewJID(n, types.DefaultUserServer)
	}
	j, _ := types.ParseJID(p)
	return j
}

func (s *session) logout(w http.ResponseWriter, r *http.Request) {
	cli := s.loggedIn(w)
	if cli == nil {
		return
	}
	if err := cli.Logout(r.Context()); err != nil {
		fail(w, http.StatusBadGateway, err)
		return
	}
	s.b.forget(s.user)
	s.setDevice(s.b.store.NewDevice())
	reply(w, http.StatusOK, map[string]any{"ok": true})
}

// media: a file of a message, fetched from WhatsApp and decrypted, by the details its `files`
// entry carried: written to a temporary file (a video can be large), then streamed back.
func (s *session) media(w http.ResponseWriter, r *http.Request) {
	var f file
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&f); err != nil {
		fail(w, http.StatusBadRequest, err)
		return
	}
	cli := s.client()
	if cli.Store.ID == nil {
		fail(w, http.StatusConflict, fmt.Errorf("not linked"))
		return
	}
	tmp, err := os.CreateTemp("", "media-*")
	if err != nil {
		fail(w, http.StatusInternalServerError, err)
		return
	}
	defer os.Remove(tmp.Name())
	defer tmp.Close()
	err = cli.DownloadMediaWithPathToFile(r.Context(), f.Path, f.EncSHA256, f.SHA256, f.MediaKey, whatsmeow.MediaType(f.MediaType), "", false, tmp)
	if err != nil {
		// gone from WhatsApp's servers (too old) is for good; the rest may pass on a retry
		status := http.StatusBadGateway
		if errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith404) || errors.Is(err, whatsmeow.ErrMediaDownloadFailedWith410) {
			status = http.StatusGone
		}
		fail(w, status, err)
		return
	}
	info, err := tmp.Stat()
	if err != nil {
		fail(w, http.StatusInternalServerError, err)
		return
	}
	if _, err := tmp.Seek(0, io.SeekStart); err != nil {
		fail(w, http.StatusInternalServerError, err)
		return
	}
	if f.Mime != "" {
		w.Header().Set("Content-Type", f.Mime)
	}
	w.Header().Set("Content-Length", fmt.Sprint(info.Size()))
	if _, err := io.Copy(w, tmp); err != nil {
		log.Printf("%s: media: %v", s.user, err)
	}
}

// avatar: a person's profile picture, as WhatsApp lets the user see it (their privacy settings
// can hide it): a link to the full picture, for a while.
func (s *session) avatar(w http.ResponseWriter, r *http.Request) {
	number := strings.TrimPrefix(strings.TrimSpace(r.URL.Query().Get("phone")), "+")
	if number == "" {
		fail(w, http.StatusBadRequest, fmt.Errorf("phone needed"))
		return
	}
	cli := s.client()
	if cli.Store.ID == nil {
		fail(w, http.StatusConflict, fmt.Errorf("not linked"))
		return
	}
	info, err := cli.GetProfilePictureInfo(r.Context(), types.NewJID(number, types.DefaultUserServer), &whatsmeow.GetProfilePictureParams{})
	switch {
	case errors.Is(err, whatsmeow.ErrProfilePictureNotSet), errors.Is(err, whatsmeow.ErrProfilePictureUnauthorized):
		fail(w, http.StatusNotFound, err)
	case err != nil:
		fail(w, http.StatusBadGateway, err)
	case info == nil || info.URL == "":
		fail(w, http.StatusNotFound, fmt.Errorf("no picture"))
	default:
		reply(w, http.StatusOK, map[string]any{"url": info.URL, "id": info.ID})
	}
}
