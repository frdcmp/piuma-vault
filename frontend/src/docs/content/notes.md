# Notes

Notes are the heart of the vault: markdown documents organized into folders, with
tags, links between them, a trash, and search by words and by meaning. The feature is the `notes`
app on the backend and the `/notes` vault on the web (plus the mobile VaultHome
screen).

## Organization

Notes support full CRUD with folders and tags. You can browse folder contents,
search and rename folders, and list all tags in use. The web vault presents this
as a resizable tree sidebar with tabbed editing.

## Trash (soft delete)

Deleting a note moves it to the trash rather than destroying it. From the trash you
can restore a note, delete it permanently, or empty the trash entirely. The web
exposes this through the **Trash** admin page (hooks: `useTrash`, `useRestoreNote`,
`usePermanentlyDeleteNote`, `useEmptyTrash`).

## Search

**Ctrl+K** (or the magnifier in the top bar) searches every note, by its words and by
its meaning, and opens it at the section that matched. The same search answers over MCP
(`notes_search`) and the assistant's `search_notes`. **Ask your notes**, in the same
box, reads the best passages and answers from them, with its sources (`notes_ask`).

A note is cut into sections at its headings, and each section has its own vector
(`note_sections`, pgvector). Any change to a note, whoever made it, clears its
`indexed_at`; the `embedding-worker` cuts it again and asks the embeddings endpoint
only for the sections that changed. Until then the words already match.

The endpoint is `AI_URL` with the server's key, `AI_KEY`; `VAULT_EMBED_MONTHLY_TOKENS`
caps what one vault may embed in a month.

## Links

`[[Another note]]` links to a note by its title. Beside a note are its headings, the
notes that link to it and the ones it links to (`note_links`); a link to a note that
isn't there yet writes it.

## The editor

Milkdown (`@milkdown/kit`), over the note's own markdown:

- `/` at the start of a line or after a space: headings, lists, to-dos, callouts, a table,
  code, a diagram.
- `[[` finds a note to link.
- Selecting text shows a bar: bold, italic, strikethrough, code, a link, a heading; in a
  table, its rows and columns.
- `> [!note]` (tip, important, warning, caution) is a callout.
- Files are pasted or dropped in.

Only what you edit is written again: every other block is saved exactly as it was
(`pages/notes/editor/keepSource.js`), so a note written elsewhere keeps its formatting and
its history shows only real changes.

## History

Every save is a version. The clock in the note's bar shows each change, who made it (you,
an AI agent, a share link, the recorder, Pigeon) and what it changed, and puts back what
was there before. What you type within ten minutes counts as one change.

Public share pages and the mobile app render markdown read-only with
`react-markdown` + `remark-gfm`, with custom renderers for embedded attachments
(images inline; video/audio/PDF/file as rich boxes).

## Live sync

The notes SSE bus emits Created/Updated/Deleted events. The web hook
`useNotesLiveUpdates` and the mobile SSE subscription keep every open device in
sync — when a note changes anywhere, other clients re-fetch.
