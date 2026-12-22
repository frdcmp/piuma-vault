package session

import (
	"context"
	"log"
	"strings"
	"sync"
	"time"

	"github.com/beeper/line/pkg/line"
)

// Person is someone on LINE as the account sees them: the name the user gave them in LINE,
// else their own, and their picture.
type Person struct {
	Mid     string `json:"mid"`
	Name    string `json:"name,omitempty"`
	Picture string `json:"picture,omitempty"` // a link to their profile picture, when they have one
}

// names: who people and groups are, for an hour.
type names struct {
	mu     sync.Mutex
	people map[string]cachedPerson
	groups map[string]cachedName
}

type cachedPerson struct {
	p  Person
	at time.Time
}

type cachedName struct {
	name string
	at   time.Time
}

const namesFor = time.Hour

func pictureURL(path string) string {
	if path == "" {
		return ""
	}
	return "https://profile.line-scdn.net" + path
}

func personOf(c line.Contact) Person {
	name := strings.TrimSpace(c.DisplayNameOverridden)
	if name == "" {
		name = strings.TrimSpace(c.DisplayName)
	}
	return Person{Mid: c.Mid, Name: name, Picture: pictureURL(c.PicturePath)}
}

// People looks people up by their ids, from LINE when not known in the last hour.
func (s *Session) People(ctx context.Context, mids []string) map[string]Person {
	out := map[string]Person{}
	var ask []string
	s.names.mu.Lock()
	if s.names.people == nil {
		s.names.people = map[string]cachedPerson{}
	}
	for _, mid := range mids {
		if c, ok := s.names.people[mid]; ok && time.Since(c.at) < namesFor {
			out[mid] = c.p
		} else if mid != "" {
			ask = append(ask, mid)
		}
	}
	s.names.mu.Unlock()
	for len(ask) > 0 {
		batch := ask[:min(len(ask), 100)]
		ask = ask[len(batch):]
		res, err := callValue(s, ctx, func(c *line.Client) (*line.ContactsResponse, error) { return c.GetContactsV2(batch) })
		if err != nil {
			continue
		}
		s.names.mu.Lock()
		for mid, w := range res.Contacts {
			p := personOf(w.Contact)
			if p.Mid == "" {
				p.Mid = mid
			}
			s.names.people[mid] = cachedPerson{p, time.Now()}
			out[mid] = p
		}
		s.names.mu.Unlock()
	}
	return out
}

// Person is one person, as People.
func (s *Session) Person(ctx context.Context, mid string) Person {
	if p, ok := s.People(ctx, []string{mid})[mid]; ok {
		return p
	}
	return Person{Mid: mid}
}

// GroupName is a group's name ("" for a room, which has none, or when LINE doesn't say).
func (s *Session) GroupName(ctx context.Context, chat string) string {
	if toTypeOf(chat) != toGroup {
		return ""
	}
	s.names.mu.Lock()
	if s.names.groups == nil {
		s.names.groups = map[string]cachedName{}
	}
	c, ok := s.names.groups[chat]
	s.names.mu.Unlock()
	if ok && time.Since(c.at) < namesFor {
		return c.name
	}
	res, err := callValue(s, ctx, func(c *line.Client) (*line.GetChatsResponse, error) { return c.GetChats([]string{chat}, false, false) })
	if err != nil {
		log.Printf("group name of %s…: %v", chat[:min(len(chat), 6)], err)
		return c.name
	}
	name := ""
	for _, g := range res.Chats {
		if g.ChatMid == chat {
			name = g.ChatName
		}
	}
	if name == "" {
		log.Printf("group name of %s…: LINE gave none (%d chat(s) back)", chat[:min(len(chat), 6)], len(res.Chats))
	}
	s.names.mu.Lock()
	s.names.groups[chat] = cachedName{name, time.Now()}
	s.names.mu.Unlock()
	return name
}

// Friends is the account's friends list (LINE's address book), as People.
func (s *Session) Friends(ctx context.Context) ([]Person, error) {
	ids, err := callValue(s, ctx, func(c *line.Client) ([]string, error) { return c.GetAllContactIds() })
	if err != nil {
		return nil, err
	}
	found := s.People(ctx, ids)
	out := make([]Person, 0, len(found))
	for _, mid := range ids {
		if p, ok := found[mid]; ok {
			out = append(out, p)
		}
	}
	return out, nil
}
