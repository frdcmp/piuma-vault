package session

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"strconv"
	"strings"
	"sync"
	"time"

	gen "github.com/beeper/line/pkg"
	"github.com/beeper/line/pkg/e2ee"
	"github.com/beeper/line/pkg/line"
	"github.com/beeper/line/pkg/ltsm"
)

// LINE's operation types this package acts on (the connector's consts.go).
const (
	opSendMessage    = 25 // a message the account sent (from the phone, or from here)
	opReceiveMessage = 26 // a message to the account
	opSendContent    = 43 // the account's own media message, once its file is uploaded
)

// LINE's content types (consts.go): what a message is.
const (
	ContentText     = 0
	ContentImage    = 1
	ContentVideo    = 2
	ContentAudio    = 3
	ContentCall     = 6
	ContentSticker  = 7
	ContentContact  = 13
	ContentFile     = 14
	ContentLocation = 15
	ContentSystem   = 18
	ContentFlex     = 22 // a card an official account draws (Flex Message)
)

// LINE's chat kinds, by the first letter of a chat's id: u… a person, c… a group, r… a room
// (an unnamed multi-person chat).
const (
	toUser  = 0
	toRoom  = 1
	toGroup = 2
)

// IsGroup: the chat is a group or a room, not a person (either id form, any case).
func IsGroup(chat string) bool { return toTypeOf(chat) != toUser }

func toTypeOf(mid string) int {
	switch strings.ToLower(mid[:min(1, len(mid))]) {
	case "c":
		return toGroup
	case "r":
		return toRoom
	}
	return toUser
}

// Message is one message as Pigeon reads it.
type Message struct {
	ID          string    `json:"id"`
	Chat        string    `json:"chat"` // the person's id for a 1:1 chat, else the group's or room's
	From        string    `json:"from"`
	FromMe      bool      `json:"from_me"`
	At          time.Time `json:"at"`
	ContentType int       `json:"content_type"`
	Text        string    `json:"text,omitempty"`
	// Sealed: encrypted with Letter Sealing. Unreadable: it was, and couldn't be opened.
	Sealed     bool `json:"sealed,omitempty"`
	Unreadable bool `json:"unreadable,omitempty"`
	// what isn't text, in words ("sticker", "location: …"), and the files to fetch (Download)
	Kinds   []string `json:"kinds,omitempty"`
	Files   []File   `json:"files,omitempty"`
	ReplyTo string   `json:"reply_to,omitempty"` // the id of the message it answers
	// for a stored copy of what LINE sent, when Pigeon needs a field this package doesn't read
	Metadata map[string]string `json:"-"`
}

// ErrSignedOut: LINE ended the session (signed out elsewhere, the Chrome extension took the seat,
// or the tokens can't be renewed): a new login is needed.
var ErrSignedOut = errors.New("LINE signed this session out: sign in again")

type peerKey struct {
	raw     int
	pub     string
	noE2EE  bool
	checked time.Time
}

// Session is a signed-in account: open, listened to, sent from.
type Session struct {
	mu    sync.Mutex
	saved Saved
	save  func(Saved) error // keeps Saved when it changes (tokens renewed, the revision moved on)

	keys     *e2ee.Manager
	peerKeys map[string]peerKey
	obs      line.OBSTokenCache
	names    names
}

// Open starts a session from what a login saved. save is called whenever Saved changes and
// must keep it (the bridge's volume).
func Open(ctx context.Context, saved Saved, save func(Saved) error) (*Session, error) {
	s := &Session{saved: saved, save: save, peerKeys: map[string]peerKey{}}
	mgr, err := e2ee.NewManager()
	if err != nil {
		return nil, fmt.Errorf("start the encryption runtime: %w", err)
	}
	s.keys = mgr
	if len(saved.ExportedKeyMap) > 0 {
		if err := mgr.LoadMyKeyFromExportedMap(saved.ExportedKeyMap); err != nil {
			mgr.Close()
			return nil, fmt.Errorf("load the account's keys: %w", err)
		}
	}
	// Storage is for files only: a failure here leaves text working.
	if ei3, err := s.client().GetEncryptedIdentityV3(); err == nil {
		_ = mgr.InitStorage(ei3.WrappedNonce, ei3.KDFParameter1, ei3.KDFParameter2)
	} else if line.IsLoggedOut(err) {
		mgr.Close()
		return nil, ErrSignedOut
	}
	// A Chrome extension session turns the phone's notifications off by default: turn them back on.
	off := false
	_ = s.call(ctx, func(c *line.Client) error {
		return c.UpdateSettingsAttributes2Context(ctx, reqSeq(), []int{line.SettingsAttributeNotificationDisabledWithSub},
			line.Settings{NotificationDisabledWithSub: &off})
	})
	return s, nil
}

// Close frees the encryption runtime.
func (s *Session) Close() { s.keys.Close() }

// Saved is what the session holds now.
func (s *Session) Saved() Saved {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.saved
}

func (s *Session) client() *line.Client {
	s.mu.Lock()
	token := s.saved.AccessToken
	s.mu.Unlock()
	c := line.NewClient(token)
	c.OBSTokenCache = &s.obs
	return c
}

func (s *Session) update(change func(*Saved)) {
	s.mu.Lock()
	change(&s.saved)
	saved := s.saved
	s.mu.Unlock()
	if s.save != nil {
		_ = s.save(saved)
	}
}

// renew trades the refresh token for new tokens.
func (s *Session) renew() error {
	s.mu.Lock()
	access, refresh := s.saved.AccessToken, s.saved.RefreshToken
	s.mu.Unlock()
	if refresh == "" {
		return ErrSignedOut
	}
	res, err := line.NewClient(access).RefreshAccessToken(refresh)
	if err != nil {
		if line.IsLoggedOut(err) || line.IsAuthError(err) {
			return ErrSignedOut
		}
		return fmt.Errorf("renew the tokens: %w", err)
	}
	s.obs.Invalidate()
	s.update(func(v *Saved) {
		v.AccessToken = res.AccessToken
		if res.RefreshToken != "" {
			v.RefreshToken = res.RefreshToken
		}
	})
	return nil
}

// call runs one request, renewing the tokens once when LINE says they are no longer good.
func (s *Session) call(ctx context.Context, do func(*line.Client) error) error {
	err := do(s.client())
	if err == nil || ctx.Err() != nil {
		return err
	}
	if line.IsLoggedOut(err) {
		return ErrSignedOut
	}
	if !line.IsAuthError(err) && !line.IsRefreshRequired(err) {
		return err
	}
	if rerr := s.renew(); rerr != nil {
		return rerr
	}
	return do(s.client())
}

func callValue[T any](s *Session, ctx context.Context, do func(*line.Client) (T, error)) (T, error) {
	var out T
	err := s.call(ctx, func(c *line.Client) error {
		v, err := do(c)
		out = v
		return err
	})
	return out, err
}

var seq struct {
	sync.Mutex
	last int64
}

// reqSeq numbers a request LINE echoes back in its operation: unique, rising.
func reqSeq() int64 {
	seq.Lock()
	defer seq.Unlock()
	n := time.Now().UnixMilli() % 1_000_000_000
	if n <= seq.last {
		n = seq.last + 1
	}
	seq.last = n
	return n
}

func isTerminalCrypto(err error) bool {
	return errors.Is(err, ltsm.ErrAbort) || errors.Is(err, gen.ErrRunnerClosed)
}

// ---- keys ----

// peerKeyFor is a person's current public key (negotiated), cached.
func (s *Session) peerKeyFor(ctx context.Context, mid string) (int, string, error) {
	s.mu.Lock()
	cached, ok := s.peerKeys[mid]
	s.mu.Unlock()
	if ok {
		if cached.noE2EE && time.Since(cached.checked) < 10*time.Minute {
			return 0, "", line.ErrNoUsableE2EEPublicKey
		}
		if !cached.noE2EE && cached.pub != "" {
			s.keys.RegisterPeerPublicKey(cached.raw, cached.pub)
			return cached.raw, cached.pub, nil
		}
	}
	res, err := callValue(s, ctx, func(c *line.Client) (*line.E2EEPublicKey, error) { return c.NegotiateE2EEPublicKey(mid) })
	if err != nil {
		if line.IsNoUsableE2EEPublicKey(err) {
			s.mu.Lock()
			s.peerKeys[mid] = peerKey{noE2EE: true, checked: time.Now()}
			s.mu.Unlock()
		}
		return 0, "", err
	}
	return s.remember(mid, res)
}

// peerKeyByID is a person's key with this id (the one a message names), cached.
func (s *Session) peerKeyByID(ctx context.Context, mid string, keyID int) (int, string, error) {
	s.mu.Lock()
	cached, ok := s.peerKeys[mid]
	s.mu.Unlock()
	if ok && cached.raw == keyID && cached.pub != "" {
		s.keys.RegisterPeerPublicKey(cached.raw, cached.pub)
		return cached.raw, cached.pub, nil
	}
	res, err := callValue(s, ctx, func(c *line.Client) (*line.E2EEPublicKey, error) { return c.GetE2EEPublicKey(mid, 1, keyID) })
	if err != nil {
		return 0, "", err
	}
	raw, pub, err := s.remember(mid, res)
	if err == nil && raw != keyID {
		return 0, "", fmt.Errorf("LINE gave key %d for key %d", raw, keyID)
	}
	return raw, pub, err
}

func (s *Session) remember(mid string, res *line.E2EEPublicKey) (int, string, error) {
	id, err := res.KeyID.Int64()
	if err != nil {
		return 0, "", err
	}
	pk := peerKey{raw: int(id), pub: res.PublicKey}
	s.mu.Lock()
	s.peerKeys[mid] = pk
	s.mu.Unlock()
	s.keys.RegisterPeerPublicKey(pk.raw, pk.pub)
	return pk.raw, pk.pub, nil
}

// groupKey makes sure the group's key with this id (0: its latest) is open.
func (s *Session) groupKey(ctx context.Context, chat string, groupKeyID int) error {
	if groupKeyID > 0 && s.keys.HasGroupKey(chat, groupKeyID) {
		return nil
	}
	shared, err := callValue(s, ctx, func(c *line.Client) (*line.E2EEGroupSharedKey, error) {
		if groupKeyID > 0 {
			return c.GetE2EEGroupSharedKey(chat, groupKeyID)
		}
		return c.GetLastE2EEGroupSharedKey(chat)
	})
	if err != nil {
		return err
	}
	if shared == nil {
		return fmt.Errorf("no group key for %s", chat)
	}
	if _, _, err := s.peerKeyFor(ctx, shared.Creator); err != nil {
		return fmt.Errorf("the group key's creator: %w", err)
	}
	if _, _, err := s.peerKeyByID(ctx, shared.Creator, shared.CreatorKeyID); err != nil {
		return fmt.Errorf("the group key's creator key %d: %w", shared.CreatorKeyID, err)
	}
	if _, err := s.keys.UnwrapGroupSharedKey(chat, shared); err != nil {
		return fmt.Errorf("open the group key: %w", err)
	}
	return nil
}

// ---- receiving ----

func chatOf(msg *line.Message, op int) string {
	if msg.ToType == toRoom || msg.ToType == toGroup {
		return msg.To
	}
	if op == opSendMessage || op == opSendContent {
		return msg.To
	}
	return msg.From
}

// read turns a LINE message into Pigeon's, opening it when it is sealed: the connector's
// decryptMessageBody (the peer's or the group's key fetched when missing, then once more).
func (s *Session) read(ctx context.Context, msg *line.Message, op int) Message {
	out := Message{
		ID: msg.ID, Chat: chatOf(msg, op), From: msg.From, ContentType: msg.ContentType,
		Text: msg.Text, Metadata: msg.ContentMetadata, ReplyTo: msg.RelatedMessageID,
	}
	out.FromMe = msg.From == s.Saved().Mid
	if ms, err := msg.CreatedTime.Int64(); err == nil && ms > 0 {
		out.At = time.UnixMilli(ms).UTC()
	} else {
		out.At = time.Now().UTC()
	}
	// a sealed body is JSON: {"text": …} for text, the file's key and name, a location…
	body := ""
	if len(msg.Chunks) > 0 {
		out.Sealed = true
		opened, err := s.open(ctx, msg, out.Chat)
		if err != nil {
			out.Unreadable = true
			out.Text = ""
			return out
		}
		body = opened
		out.Text = ""
		if msg.ContentType == ContentText {
			out.Text = opened
			var t struct {
				Text *string `json:"text"`
			}
			if strings.HasPrefix(opened, "{") && json.Unmarshal([]byte(opened), &t) == nil && t.Text != nil {
				out.Text = *t.Text
			}
		}
	}
	if msg.ContentType != ContentText {
		out.Text = richText(msg)
		if out.Text == "" {
			out.Kinds, out.Files = contentOf(msg, body)
		}
	}
	return out
}

func (s *Session) open(ctx context.Context, msg *line.Message, chat string) (string, error) {
	n := len(msg.Chunks)
	group := msg.ToType == toRoom || msg.ToType == toGroup
	if n < 5 {
		return "", errors.New("a sealed message with too few parts")
	}
	senderKeyID, _ := e2ee.DecodeKeyID(msg.Chunks[n-2])
	if group {
		// [first, body, tag, sender key, group key]
		if senderKeyID != 0 && !s.keys.IsMyKey(senderKeyID) && !s.keys.HasPeerPublicKey(senderKeyID) {
			_, _, _ = s.peerKeyByID(ctx, msg.From, senderKeyID)
		}
		if gk, err := e2ee.DecodeKeyID(msg.Chunks[n-1]); err == nil && gk != 0 {
			_ = s.groupKey(ctx, chat, gk)
		}
		text, keyID, err := s.keys.DecryptGroupMessage(msg, chat)
		if err == nil || isTerminalCrypto(err) || keyID == 0 {
			return text, err
		}
		if ferr := s.groupKey(ctx, chat, keyID); ferr != nil {
			return "", ferr
		}
		text, _, err = s.keys.DecryptGroupMessage(msg, chat)
		return text, err
	}
	// 1:1: [first, body, tag, sender key, receiver key]; ours when the sender key is one of ours
	receiverKeyID, _ := e2ee.DecodeKeyID(msg.Chunks[n-1])
	peerMid, peerRaw := msg.From, senderKeyID
	if s.keys.IsMyKey(senderKeyID) {
		peerMid, peerRaw = msg.To, receiverKeyID
	}
	if peerRaw != 0 && !s.keys.IsMyKey(peerRaw) && !s.keys.HasPeerPublicKey(peerRaw) {
		if _, _, err := s.peerKeyByID(ctx, peerMid, peerRaw); err != nil {
			_, _, _ = s.peerKeyFor(ctx, peerMid)
		}
	}
	text, err := s.keys.DecryptMessageV2(msg)
	if err == nil || isTerminalCrypto(err) {
		return text, err
	}
	if peerRaw != 0 {
		if _, _, kerr := s.peerKeyByID(ctx, peerMid, peerRaw); kerr != nil {
			_, _, _ = s.peerKeyFor(ctx, peerMid)
		}
	}
	return s.keys.DecryptMessageV2(msg)
}

// Listen receives until ctx ends or LINE signs the session out (ErrSignedOut), reconnecting on
// its own: every message, the account's own included, goes to got. From the revision Saved
// holds (nothing missed since), or from now on the first time.
func (s *Session) Listen(ctx context.Context, got func(Message)) error {
	rev := s.Saved().OpRevision
	if rev <= 0 {
		r, err := callValue(s, ctx, func(c *line.Client) (int64, error) { return c.GetLastOpRevisionContext(ctx) })
		if err != nil {
			if errors.Is(err, ErrSignedOut) {
				return err
			}
			return fmt.Errorf("where to start: %w", err)
		}
		rev = r
	}
	savedAt := time.Now()
	keep := func(force bool) {
		if rev > s.Saved().OpRevision && (force || time.Since(savedAt) > 30*time.Second) {
			r := rev
			s.update(func(v *Saved) { v.OpRevision = r })
			savedAt = time.Now()
		}
	}
	defer keep(true)

	delay := time.Second
	for ctx.Err() == nil {
		listenCtx, stop := context.WithCancelCause(ctx)
		errReconnect := errors.New("reconnect")
		err := s.client().ListenSSE(listenCtx, rev, func(event, data string) {
			delay = time.Second
			switch event {
			case "reconnect":
				stop(errReconnect)
			case "fullSync":
				var p struct {
					NextRevision string `json:"nextRevision"`
				}
				if json.Unmarshal([]byte(data), &p) == nil {
					if n, _ := strconv.ParseInt(p.NextRevision, 10, 64); n > rev {
						rev = n
						keep(true)
						stop(errReconnect)
					}
				}
			case "talkException":
				stop(line.NewSSETalkException(data))
			case "operation":
				var op line.Operation
				if json.Unmarshal([]byte(data), &op) != nil {
					return
				}
				if r, _ := op.Revision.Int64(); r > rev {
					rev = r
				}
				if op.Message != nil && (op.Type == opSendMessage || op.Type == opReceiveMessage || op.Type == opSendContent) {
					media := op.Message.ContentType == ContentImage || op.Message.ContentType == ContentVideo ||
						op.Message.ContentType == ContentAudio || op.Message.ContentType == ContentFile
					// an own media message comes twice: skip the one before its file is uploaded
					if !(op.Type == opSendMessage && media) && !(op.Type == opSendContent && !media) && op.Message.ContentType != ContentSystem {
						got(s.read(ctx, op.Message, op.Type))
					}
				}
				keep(false)
			}
		})
		cause := context.Cause(listenCtx)
		stop(nil)
		if ctx.Err() != nil {
			return nil
		}
		if cause != nil && !errors.Is(cause, context.Canceled) && !errors.Is(cause, errReconnect) {
			err = cause
		}
		if errors.Is(cause, errReconnect) {
			continue
		}
		if err != nil && !errors.Is(err, io.EOF) {
			if line.IsLoggedOut(err) {
				return ErrSignedOut
			}
			if line.IsAuthError(err) || line.IsRefreshRequired(err) {
				if rerr := s.renew(); errors.Is(rerr, ErrSignedOut) {
					return ErrSignedOut
				}
			}
		}
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(delay):
		}
		delay = min(delay*2, time.Minute)
	}
	return nil
}

// ---- sending ----

// SendText sends text to a chat (a person's, a group's or a room's id), sealed when the chat
// can be (the other person, or every member, has Letter Sealing on), else as plain text. replyTo:
// the id of the message it answers, shown quoted over it ("" for none).
func (s *Session) SendText(ctx context.Context, chat, text, replyTo string) (Message, error) {
	payload, _ := json.Marshal(map[string]string{"text": text})
	chunks, peerKey, err := s.seal(ctx, chat, ContentText, payload, s.Saved().NoE2EE)
	if err != nil {
		return Message{}, err
	}
	msg := s.outgoing(chat, ContentText, map[string]string{}, replyTo)
	if chunks == nil {
		msg.Text = text
	} else {
		msg.Chunks = chunks
		msg.ContentMetadata["e2eeVersion"] = strconv.Itoa(e2ee.ChunksVersion(chunks))
	}
	sent, err := s.post(ctx, msg, payload, peerKey)
	if err != nil {
		return Message{}, err
	}
	out := Message{ID: sent.ID, Chat: chat, From: msg.From, FromMe: true, ContentType: ContentText, Text: text, Sealed: chunks != nil, ReplyTo: replyTo}
	out.At = sentAt(sent, msg)
	return out, nil
}

// seal: a message's payload sealed for chat (Letter Sealing), with the peer's key it was sealed
// with in a person's chat (0 in a group). No chunks: the chat can't be sealed (a member with
// Letter Sealing off, the group without a key, the person without a usable key), or plain asked
// it not to be: the message goes as it is.
func (s *Session) seal(ctx context.Context, chat string, contentType int, payload []byte, plain bool) ([]string, int, error) {
	if plain {
		return nil, 0, nil
	}
	me := s.Saved().Mid
	if toTypeOf(chat) != toUser {
		if err := s.groupKey(ctx, chat, 0); err != nil {
			if line.IsMemberSettingsOff(err) || line.IsGroupKeyNotFound(err) {
				return nil, 0, nil
			}
			return nil, 0, fmt.Errorf("the group's key: %w", err)
		}
		chunks, err := s.keys.EncryptGroupMessageRaw(chat, me, contentType, payload)
		if err != nil {
			return nil, 0, fmt.Errorf("seal for the group: %w", err)
		}
		return chunks, 0, nil
	}
	myRaw, myKeyID, err := s.keys.MyKeyIDs()
	if err != nil {
		return nil, 0, fmt.Errorf("the account's own key: %w", err)
	}
	peerRaw, peerPub, err := s.peerKeyFor(ctx, chat)
	switch {
	case line.IsNoUsableE2EEPublicKey(err):
		return nil, 0, nil
	case err != nil:
		return nil, 0, fmt.Errorf("their key: %w", err)
	}
	chunks, err := s.keys.EncryptMessageV2Raw(chat, me, myKeyID, peerPub, myRaw, peerRaw, contentType, payload)
	if err != nil {
		return nil, 0, fmt.Errorf("seal: %w", err)
	}
	return chunks, peerRaw, nil
}

// outgoing: a message from the account to chat, answering replyTo ("" for none), its chunks or
// text still to set.
func (s *Session) outgoing(chat string, contentType int, meta map[string]string, replyTo string) *line.Message {
	now := time.Now().UnixMilli()
	msg := &line.Message{
		ID: fmt.Sprintf("local-%d", now), From: s.Saved().Mid, To: chat, ToType: toTypeOf(chat),
		CreatedTime: json.Number(strconv.FormatInt(now, 10)), ContentType: contentType, ContentMetadata: meta,
		HasContent: contentType != ContentText && contentType != ContentLocation,
	}
	if replyTo != "" {
		msg.RelatedMessageID, msg.MessageRelationType, msg.RelatedMessageServiceCode = replyTo, 3, 1
	}
	return msg
}

// post sends msg. A sealed one to a person whose key changed since it was cached goes once more,
// sealed again (payload) with the key LINE has now (peerKey: the one it was sealed with).
func (s *Session) post(ctx context.Context, msg *line.Message, payload []byte, peerKey int) (*line.Message, error) {
	sent, err := callValue(s, ctx, func(c *line.Client) (*line.Message, error) { return c.SendMessage(reqSeq(), msg) })
	chat := msg.To
	if err != nil && toTypeOf(chat) == toUser && msg.Chunks != nil && line.IsE2EEReceiverKeyRejected(err) {
		s.mu.Lock()
		if s.peerKeys[chat].raw == peerKey {
			delete(s.peerKeys, chat)
		}
		s.mu.Unlock()
		myRaw, myKeyID, kerr := s.keys.MyKeyIDs()
		peerRaw, peerPub, perr := s.peerKeyFor(ctx, chat)
		if kerr == nil && perr == nil && peerRaw != peerKey {
			if c, eerr := s.keys.EncryptMessageV2Raw(chat, msg.From, myKeyID, peerPub, myRaw, peerRaw, msg.ContentType, payload); eerr == nil {
				msg.Chunks = c
				msg.ContentMetadata["e2eeVersion"] = strconv.Itoa(e2ee.ChunksVersion(c))
				sent, err = callValue(s, ctx, func(c *line.Client) (*line.Message, error) { return c.SendMessage(reqSeq(), msg) })
			}
		}
	}
	return sent, err
}

// sentAt: when LINE says a sent message was, else when it was made here.
func sentAt(sent, msg *line.Message) time.Time {
	if ms, err := sent.CreatedTime.Int64(); err == nil && ms > 0 {
		return time.UnixMilli(ms).UTC()
	}
	ms, _ := msg.CreatedTime.Int64()
	return time.UnixMilli(ms).UTC()
}

// Read tells LINE the user read a chat up to this message (the other side sees "Read").
func (s *Session) Read(ctx context.Context, chat, messageID string) error {
	return s.call(ctx, func(c *line.Client) error { return c.SendChatChecked(reqSeq(), chat, messageID) })
}

// ---- chats and people ----

// Chat is one of the account's chats, newest first.
type Chat struct {
	ID     string    `json:"id"`
	Name   string    `json:"name"`
	Group  bool      `json:"group"`
	Unread int       `json:"unread"`
	Last   *Message  `json:"last,omitempty"`
	At     time.Time `json:"at"`
}

// Chats lists the recent chats with their latest message, at most limit.
func (s *Session) Chats(ctx context.Context, limit int) ([]Chat, error) {
	boxes, err := callValue(s, ctx, func(c *line.Client) (*line.MessageBoxesResponse, error) {
		return c.GetMessageBoxes(line.MessageBoxesOptions{ActiveOnly: true, MessageBoxCountLimit: limit, WithUnreadCount: true, LastMessagesPerMessageBoxCount: 1})
	})
	if err != nil {
		return nil, err
	}
	var peopleIDs []string
	chats := make([]Chat, 0, len(boxes.MessageBoxes))
	for _, b := range boxes.MessageBoxes {
		ch := Chat{ID: b.ID, Group: toTypeOf(b.ID) != toUser}
		if n, err := b.UnreadCount.Int64(); err == nil {
			ch.Unread = int(n)
		}
		if len(b.LastMessages) > 0 {
			m := b.LastMessages[0]
			op := opReceiveMessage
			if m.From == s.Saved().Mid {
				op = opSendMessage
			}
			read := s.read(ctx, &m, op)
			ch.Last, ch.At = &read, read.At
		}
		if !ch.Group {
			peopleIDs = append(peopleIDs, b.ID)
		}
		chats = append(chats, ch)
	}
	people := s.People(ctx, peopleIDs)
	for i := range chats {
		if chats[i].Group {
			chats[i].Name = s.GroupName(ctx, chats[i].ID)
		} else {
			chats[i].Name = people[chats[i].ID].Name
		}
	}
	return chats, nil
}

// Recent is a chat's latest messages, oldest first, at most limit.
func (s *Session) Recent(ctx context.Context, chat string, limit int) ([]Message, error) {
	msgs, err := callValue(s, ctx, func(c *line.Client) ([]*line.Message, error) { return c.GetRecentMessagesV2(chat, limit) })
	if err != nil {
		return nil, err
	}
	me := s.Saved().Mid
	out := make([]Message, 0, len(msgs))
	for i := len(msgs) - 1; i >= 0; i-- {
		m := msgs[i]
		if m == nil || m.ContentType == ContentSystem {
			continue
		}
		op := opReceiveMessage
		if m.From == me {
			op = opSendMessage
		}
		out = append(out, s.read(ctx, m, op))
	}
	return out, nil
}

// Logout ends the session at LINE (the Chrome-extension seat is free again).
func (s *Session) Logout(ctx context.Context) error {
	return s.call(ctx, func(c *line.Client) error { return c.Logout(ctx) })
}
