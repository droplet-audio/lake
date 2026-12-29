# A protected library: the key and the locked files

A library can be locked with a key of its own, so that its files are unreadable without it.
This file is the format. It only grows.

What exists today: `lake protect` turns a library into a protected one and `lake unprotect`
turns it back (below), and so does a switch in the app's Settings. A library without `vault.json` is read and written exactly as
before.

The Lake app opens a protected library after asking for its passphrase (or its 24 recovery
words) on a screen of its own. Until then it reads nothing of the library, and every part
of the app that does starts only once it is unlocked. Quitting Lake locks it again. A library
whose protecting stopped half way, in the app or in a terminal, gets the same screen, which
says so: with the passphrase Lake first locks the files that are still plain, as `lake
protect` does, and then opens the library.

The app plays a protected library's recordings from its own memory: the recording is
unlocked there (a compressed one decoded to the WAV the player needs), handed to the window
in parts through the `lake-audio` protocol, and let go when another is played. No copy is
written to the disk, in the library or in the app's cache. On Linux, where the player
cannot read that protocol, Lake's own server on `127.0.0.1` hands it over instead
(docs/UI-API.md): the unlocked sound then crosses a connection inside this computer, which
only a request that carries the secret of this start is given.

A recording made in a protected library (the app's Record button, `lake record`) is locked
as the sound comes in: the take in `inbox/` is a locked file from its first piece, and no
plain sound is written to the disk at any time. When the recording stops, Lake sets the
sizes at the head of the take, which it could not know while it was written
(`library::finish_take`), and the take comes in like any other. A take that a crash or a
power cut ended keeps every whole piece that reached the disk (at most the last 64 KiB of
sound is lost, under a second from most microphones): the app ends it and brings it in the
next time the library is unlocked there, once nothing has written to it for ten seconds. A
take that cannot be read at a place before its last piece is not cut there: it stays in
`inbox/` as it is.

Wherever the app asks for the passphrase or sets it, the field hides what is typed and has
a button that shows it, and it is marked up as a sign-in form (a user name nobody sees, which
is the library's folder, and `current-password` or `new-password`), so that a password
manager that fills other apps' fields knows what belongs in it. The app itself offers no
saved passphrase and does not ask to save one: the web view it is drawn in does that only
for an app tied to a website (macOS) or not unless it is switched on (Windows).

Protection is turned on in the app with a box in Settings > Library, off unless it is
ticked. Lake then starts again, so that nothing has the library open, and before it opens
the library it asks for a passphrase (8 characters or more), shows the 24 recovery words
and asks three of them back. Only then are the files locked, with the same steps as `lake
protect`. Until that moment nothing is written and "Not now" opens the library as it is.
Lake does not restart for this while it is recording or working on an import. If the locking
is cut off, the next start of Lake asks for the passphrase and goes on where it stopped; the
library opens when it is done.

Protection is turned off with the same box. Lake starts again, so that nothing has the
library open, and asks for the passphrase (the 24 recovery words and, where it is on, a
fingerprint do as well) for that and not to open the library: "Keep it protected" leaves
everything as it is. With it, every file is unlocked with the same steps as `lake
unprotect`, the key a fingerprint opened leaves the Keychain, and the library opens as a
plain one. Lake does not restart for this while it is recording or working on an import. If
the unlocking is cut off, the next start of Lake asks for the passphrase again and goes on
where it stopped; the library opens when it is done.

Settings > Library also changes the passphrase of a protected library and shows its 24
recovery words again. That Lake has the library open is not enough for either: each asks
first for the passphrase, the recovery words or, where a fingerprint opens the library, a
fingerprint. So a passphrase that was forgotten is replaced with the words or the
fingerprint, and words that were lost are shown for the passphrase. A new passphrase
changes `vault.json` and no other file; the words are never written anywhere by Lake.

On a Mac with Touch ID a fingerprint can open the library in place of the passphrase. It is
off until the person says yes, and Lake asks by itself, once: "Open Lake with Touch ID?" is
the last step of protecting a library in the app, and for a library protected without it
(from a terminal, or on another computer) it is asked after the passphrase has opened it.
Either answer is final for that question; "Open with Touch ID" in Settings > Library turns
it on or off afterwards. Where the Mac's Touch ID cannot be used (no reader, no finger
enrolled, the lid shut) nothing is asked, and that box says so in macOS's own words.

With it on, Lake keeps the library's key in the login Keychain, as an entry of its own
named after the key ("Lake", "library key · <id>"). At each start Lake reads that entry to
see that it holds this library's key, and opens the library with it only after the
fingerprint. The passphrase and the recovery words open the library as before. What this is
and is not:

- macOS gives a Keychain entry to the program that made it, and asks the person before it
  gives it to another program. The fingerprint check is Lake's own step before it uses the
  entry; the Keychain does not demand a fingerprint itself. (That stronger form needs a
  provisioning profile in the signed app, which Lake does not have.)
- A copy of Lake built from source is signed differently at each build, so macOS asks for
  the login password when a new build reads the entry.
- Unticking the box removes the entry, and so does turning protection off in the app.
  `lake unprotect` does not: untick the box first.
- `lake` in a terminal does not use it and asks for the passphrase.

What a protected library does not do yet:

- get checked from the app: that is `lake protect --check` in a terminal;

Protection is a choice about privacy and not about features: what Lake does in a plain
library it does in a protected one that is unlocked. A new feature is built and tested for
both, and where one cannot work in a protected library yet it is listed here.

## Hooks, plugins and scripts

A hook, a plugin's program and a script under `scripts/` run in a protected library while it
is unlocked, with what docs/HOOKS.md and docs/PLUGINS.md promise them. They are told the
paths of a memory's files, and a program cannot read a locked file, so for the time they
run Lake lays the memory's folder out as plain files (`lake-core/src/working.rs`):

- The copy is made in `lake-working-<user id>/<library id>/<a name of its own>/` under
  `$XDG_RUNTIME_DIR` on Linux, which is kept in memory, and under the system's temporary
  folder elsewhere (and on Linux when the copy does not fit in memory). The folder is this
  account's alone (mode 0700 on a Mac and on Linux, where Lake does not use one that is a
  link, another account's, or open to others; on Windows the temporary folder is inside the
  account's own profile).
- The programs of one event, or the one program of a rule's step, run with the copy as
  their working directory. Then every file they made or changed is written into the
  memory's folder through the door every file goes through, so it is a locked file, and the
  copy is removed. The recording is never taken back, and a file a program removed stays.
- While they run, the memory's recording, transcript and note are readable files on this
  computer for anything running as this account, as they are at every moment in a plain
  library. Removing a file does not wipe its bytes from a disk.
- A copy that a crash or a power cut left behind is removed the next time the library is
  opened, the next time a program is run, and when protection is turned off. A lock file
  beside each copy, held by the Lake that made it, tells a copy in use from one left behind.
- A program is not started in a library that is still locked: the hook or the action fails
  and says so.
- `lake` run by such a program opens the library without asking, as it does in a plain
  one. Lake gives the program a pass (`lake-core/src/vault/pass.rs`) in two halves: a file
  beside the copy that holds the library's key locked with a key made for this run, and
  that one-time key with the file's path in the program's environment as `LAKE_PASS`.
  The file goes with the copy when the programs have ended, and what the environment held
  opens nothing after that. `lake protect`, `lake unprotect` and `lake passphrase` ask for
  the passphrase all the same. While it runs, the program can read the whole library
  through `lake`, as a program can in a plain library.

`lake protect` removes the copies the app's player made before the library was protected
and, run again, locks any plain file it finds where locked files live.

A Droplet sync writes its copies under `droplet/` locked (the FLAC, its note, the device's
own bytes in `raw/`, the ledger), each flushed to the disk and read back through the key
before the clip may be removed from the Droplet (`library::write_durable`). The import puts
the device's own bytes into the memory's folder too (`original.drp`), locked the same way.
While the library is locked a sync copies nothing and removes nothing from the Droplet.

Protection is against whoever gets at the files: a copied folder, a backup, a lost disk,
another account, a program that reads files. It does not hide a library from a program that
watches the terminal or the app's window while the passphrase is typed, or that reads Lake's
memory while the library is unlocked.

## From a terminal

`lake protect` on a plain library, after a plain "yes":

1. asks for a passphrase twice (at least 8 characters; not shown as it is typed, except on
   Windows, where the terminal shows it and the command says so);
2. shows the 24 recovery words, on the terminal only, and asks three of them back by number;
3. only then locks the library (`vault::switch::turn_on`, below), with a line of progress.

Anything wrong up to step 3 ends it with nothing changed. Stopped during step 3 (Ctrl-C, a
crash), `lake protect` again asks for the passphrase and goes on, and `lake unprotect` takes
it back; every other command says which of the two to run. The app goes on with it too, once
it is given the passphrase.

On a protected library `lake protect` locks any plain file found where locked files live, and
`lake protect --check` reads every locked file to its end and opens the index, changing
nothing.

`lake unprotect` asks for the passphrase and a "yes", and unlocks everything
(`switch::turn_off`).

`lake passphrase` asks for the passphrase the library has (or the 24 recovery words) and
then twice for a new one, which opens the library from then on (`vault::change_passphrase`).
Only `vault.json` is written: the key, the recovery words and every locked file stay as
they are, and so does the key a fingerprint opens. `lake passphrase --words` changes
nothing and shows the 24 recovery words again, on the terminal only.

Every other `lake` command on a protected library first prints "This library is protected."
and asks for the passphrase or the 24 recovery words (three tries at a terminal, one line
when it is piped in). The key is held for that one run. A script of the person's own can
use `lake` on a protected library only if it has been given the passphrase; a program that
Lake itself started there is given a pass instead (above).

## The key

One key pair per library (`vault::Key`, `vault::Lock`), made on the computer from the system's
random numbers. It is an age post-quantum key (ML-KEM-768 with X25519, age's
`mlkem768x25519` recipient): 32 secret bytes, and a public half that can lock a file and
cannot open one. A file copied today stays shut if X25519 alone is ever broken.

The secret half is never written to disk bare. It gets out of memory in two forms only:

- **Recovery words.** The 32 bytes as 24 words of the BIP-39 English list
  (`vault/english.txt`): 24 groups of 11 bits, the last 8 bits being the first byte of the
  SHA-256 of the 32 bytes. Only BIP-39's encoding is used, no seed is derived: the words are
  the key. Typed back, capitals, commas, line breaks and list numbers are ignored; a word
  that is not on the list is named by its place, and a wrong or misplaced word fails the
  checksum.
- **A way in**, kept in `vault.json` (below): a copy of the key locked by something the
  person has.

## `<library>/vault.json`

Its presence is what makes a library a protected one. Nothing in it is secret.

```json
{
  "vault": 1,
  "id": "01MAJ8TX2REWP1D6HYBFG5VTHZ",
  "lock": "age1pq1…",
  "made": "2026-12-23T20:18:04Z",
  "ways_in": [
    { "kind": "passphrase", "added": "2026-12-23T20:18:04Z", "key": "-----BEGIN AGE ENCRYPTED FILE-----\n…" }
  ]
}
```

| Field | Meaning |
|---|---|
| `vault` | version of this file, `1`. A higher one is refused with "written by a newer Lake" |
| `id` | a ULID that names this key for good |
| `lock` | the public half of the key, as age writes a recipient |
| `made` | when the key was made |
| `ways_in` | the locked copies of the key. `kind` says how each opens |
| `state` | absent once every file is locked. `turning-on` or `turning-off` while the library is on its way from plain to protected or back, and holds files of both kinds |

A field or a kind of way in that this Lake does not know is kept as it is when the file is
written again.

`passphrase`: `key` is an age file in text form, locked with the passphrase (age's scrypt
recipient, N = 2^18, the `age` tool's own setting: about a second and 256 MB a try), holding
the key as age's identity line (`AGE-SECRET-KEY-PQ-1…`). Setting a passphrase replaces the one
before. Lake does not open an entry that asks for more than N = 2^22.

Whatever opens the library, the key it yields is checked against `lock` before it is used: an
entry carried over from another library, or another library's recovery words, is refused as
"the key of another library".

## A locked file

An age file (<https://age-encryption.org/v1>) for the library's `lock` and nobody else: a text
header of about 1.7 KB, then the content in pieces of 64 KiB, each sealed with
ChaCha20-Poly1305. Any place in it can be read by unlocking the one piece it is in
(`Key::opened` on a reader that can seek), so a long recording need not be unlocked whole
to read a part of it (the app's player does not use this yet: it unlocks the recording it
plays whole, into memory). A file that is cut short, changed by one bit or locked with another key
does not open.

A locked file begins with the line `age-encryption.org/v1` (`vault::is_sealed`).

## What is locked, and what stays plain

In a protected library these are locked files, under the names they have in any library:

- everything under `memories/`, `trash/`, `notes/`, `learned/`, `droplet/` and `inbox/`
- `voices.json`, `searches.jsonl`, `state.json`, `about-me.md`

These stay plain: `lake.toml`, `vault.json`, `models/`, `rules/`, `hooks/`, `plugins/`,
`prompts/`, `scripts/`. They hold no recording, and Lake and the person read them before a
library is unlocked.

A file is told apart by how it begins, not by where it is: a plain file in a locked place
(put there by hand, or from before the library was protected) is read as it is, and the next
time Lake writes it, it is locked.

## How Lake reads and writes one

`Library::open_or_create` finds `vault.json` and lists the library as protected and locked
(`vault::open`); `Library::unlock` takes the key, `Library::lock` forgets it. The code that
reads and writes a memory does not know the difference. It goes through `lake-core/src/library.rs`:

| Function | Plain library | Protected library |
|---|---|---|
| `read`, `read_to_string` | `std::fs::read` | a locked file is opened with the key |
| `open` | the file | a reader that unlocks the 64 KiB piece asked for |
| `write_atomic` | written beside, then renamed | the same, locked first where files are locked |
| `append` | appended | read, added to, written again whole |
| `copy` | `std::fs::copy` | locked on the way in, plain on the way out |
| `decode`, `sha256_file` | of the file | of what is locked in it |

So a recording has the same SHA-256 in a protected library as the file it came from, and
importing that file again still finds the memory. What leaves on purpose (the notes export
and the recording it attaches) leaves plain.

While a protected library is locked, nothing in it is read and nothing is written where
locked files live. The public half of the key could lock a new file without the secret half,
but most writes follow a read ("add a line to this note"), and a read that failed must never
end in a file written over.

A path that reaches the library by another name (through a link) is the same library.

## The index

`lake.sqlite` of a protected library is a SQLCipher 4 file with the settings SQLCipher comes
with: every 4 KiB page sealed with AES-256 and checked with HMAC-SHA512, and so are the pages
SQLite keeps beside it while it is open (`lake.sqlite-wal`). The file starts with 16 random
bytes where a plain index starts with `SQLite format 3`.

Its key is made from the library key, so that nothing more has to be kept: HKDF-SHA256 of the
key's 32 bytes, no salt, the text `lake index 1` as the info (`Key::derived`), given to
SQLCipher as 32 raw bytes (`PRAGMA key = "x'…'"`), not as a passphrase.

- Every build of Lake reads its index with SQLCipher: with the system's own crypto on a
  Mac, with OpenSSL built into Lake on Linux and Windows. A build made with plain SQLite
  would take a key without a word and write a plain file, so `index::can_lock` asks the
  library it was built with, and nothing is protected or opened where the answer is no.
- `Index::open` gives the locked index of an unlocked protected library, and makes it if
  there is none. For a locked library it fails, and a plain index in a protected library is
  refused, not read. A plain library's index is the plain SQLite file it always was, opened
  with no key, and a locked file in its place is refused.
- `index::lock_file` rewrites a plain index as a locked one, with every row (what was found
  in the recordings, the event log, what the person corrected), and `index::unlock_file` does
  the reverse. The copy is written beside the index, opened on its own and counted table by
  table before it takes the index's place. No other program may have the index open
  meanwhile. The bytes of the file it replaces stay on the disk until the system reuses them,
  as with any deleted file.
- A locked index is unlocked page by page as it is read, where the system keeps a plain one
  in memory by itself. Each connection may keep up to 256 MB of pages unlocked in its own
  memory: with SQLite's usual 2 MB a search took about twice as long as on a plain index
  (measured on libraries of 35 to 700 hours), with room for the whole index as long.
- An index that is open stays readable through that `Index` after `Library::lock`. Whoever
  locks a library drops its indexes.

The index is still a cache: `lake reindex` rebuilds what was found in the recordings from
the locked files. Only the event log lives nowhere else (docs/EVENTS.md).

## Turning it on and off

`vault::switch::turn_on` makes a plain library a protected one and `turn_off` makes it plain
again; `lake protect` and `lake unprotect` call them. Nothing else may be using the library
meanwhile, and nothing checks that: the command says to close the app first.

Both go file by file through the places where locked files live, and a file is never changed
where it lies:

1. its other form is written beside it (`<name>.<ext>.tmp`) and synced to the disk;
2. that copy is read back from the disk (a locked one opened with the key) and its SHA-256
   and length are compared with the original's;
3. only then does it take the original's place, in one rename, with the original's rights
   and time of last change. A file that was written to since step 1 is left as it is and the
   call fails.

The index follows last (`index::lock_file`, `unlock_file`), and then a look that nothing is
left in the wrong form. `turn_on` ends by removing the plain copies the app's player made of
this library's recordings (`<cache>/audio.droplet.lake/playback/<memory>.wav`), deleted
memories' too; a copy it cannot remove is an error that names it.

What is written, in this order, so that a library always says truthfully what it is:

| | Turning on | Turning off |
|---|---|---|
| first | `vault.json` with `state: "turning-on"`, then `[library] format = 2` in `lake.toml` | `state: "turning-off"` |
| then | every file, then the index | every file, then the index |
| last | `state` removed | `format = 1`, then `vault.json` removed |

Stopped anywhere (a crash, the plug, a full disk, or `progress` answering `false`), the
library holds locked files and plain ones, each whole, and reads as before, because a file
is told apart by how it begins. The same call goes on from where it stopped; `turn_off` also
takes a stopped `turn_on` back. `turn_on` is refused while `state` is `turning-off`. Until a
stopped `turn_on` is finished the index is a plain one, which `Index::open` refuses.

Left as they are, and named in the answer: links, and age files that are not this library's
(locked with somebody else's key). A locked file of the library's own that cannot be read to
its end (a damaged disk) stops `turn_off` from finishing after everything else is unlocked:
`vault.json` stays, so what can still be read of the file can be read.

`switch::check` reads every locked file to its end and changes nothing.

`[library] format = 2` is what keeps a Lake that knows only plain libraries away
(`library::NewerLibrary`). A plain library stays `format = 1`, and so does a new one. A
library that says `format = 2` and has no `vault.json` is not opened
(`library::MissingVault`): read as a plain one, its locked files would be rubbish and new
ones would be written plain among them. A Lake from before the format was looked at (0.3.0
and older) knows nothing of all this and must not be pointed at a protected library.

## Without Lake

The files are age's own, so the `age` tool (1.3 or newer, for the post-quantum key) opens them:

```sh
age -d -i identity.txt transcript.json > transcript.plain.json
```

`identity.txt` holds the key's identity line, which `Key::age_identity` gives and which the
passphrase entry of `vault.json` holds (`age -d` on its `key`, with the passphrase). Two
files in `lake-core/src/vault/testdata` hold Lake to this: one locked by `age` 1.3.1 that Lake
must open, one locked by Lake when this format was new that every later Lake must open.

The index opens with the `sqlcipher` tool (4.x) and the key described above, as 64 hex
digits:

```sh
sqlcipher lake.sqlite "PRAGMA key = \"x'…'\"; SELECT title FROM memories;"
```

A third file in `testdata` is an index locked by SQLCipher 4.19 that every later Lake must
open.
