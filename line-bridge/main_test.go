package main

import "testing"

func TestAChatID(t *testing.T) {
	for chat, want := range map[string]bool{
		"u0123456789abcdef0123456789abcdef":            true,
		"c0123456789abcdef0123456789abcdef":            true,
		"r0123456789abcdef0123456789abcdef":            true,
		"x0123456789abcdef0123456789abcdef":            false, // not a chat
		"u0123456789ABCDEF0123456789abcdef":            false, // LINE writes them lowercase
		"u012":                                         false,
		"u0123456789abcdef../../etc/passwd":            false,
		"UAbcdefghijklmnopqrstuvwxyz_0123456789-ABCDE": true, // the Chrome gateway's form
		"CAbcdefghijklmnopqrstuvwxyz_0123456789-ABCDE": true,
		"UAbcdefghijklmnopqrstuvwxyz/0123456789-ABCDE": false,
		"XAbcdefghijklmnopqrstuvwxyz_0123456789-ABCDE": false,
	} {
		if got := validChat(chat); got != want {
			t.Errorf("validChat(%q) = %v", chat, got)
		}
	}
}

func TestEachUsersFileIsTheirs(t *testing.T) {
	b := &bridge{dir: t.TempDir()}
	if b.path("u1") == b.path("u2") {
		t.Fatal("two users share a file")
	}
	if _, ok := b.load("u1"); ok {
		t.Fatal("a session out of nothing")
	}
}
