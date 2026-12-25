# A protected library: the key and the locked files

A library can be locked with a key of its own, so that its files are unreadable without it.
This file is the format. It only grows.

What exists today is `lake-core/src/vault/`: the key, its recovery words, a passphrase, and
locking and opening a file. Nothing in Lake calls it yet. No command and no screen turns a
library into a protected one, and a library without `vault.json` is read and written exactly
as before.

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
(`Key::opened` on a reader that can seek), which is how a long recording is played without
unlocking all of it. A file that is cut short, changed by one bit or locked with another key
does not open.

A locked file begins with the line `age-encryption.org/v1` (`vault::is_sealed`).

## Without Lake

The files are age's own, so the `age` tool (1.3 or newer, for the post-quantum key) opens them:

```sh
age -d -i identity.txt transcript.json > transcript.plain.json
```

`identity.txt` holds the key's identity line, which `Key::age_identity` gives and which the
passphrase entry of `vault.json` holds (`age -d` on its `key`, with the passphrase). Two
files in `lake-core/src/vault/testdata` hold Lake to this: one locked by `age` 1.3.1 that Lake
must open, one locked by Lake when this format was new that every later Lake must open.
