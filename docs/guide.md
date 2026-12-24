# Audiobooks: from inbox to library

[← README](../README.md)

### From inbox to library

```
/inbox                                              /audiobooks
├── Doyle - The Hound of the Baskervilles/    ──►   ├── Arthur Conan Doyle/
│   ├── CD1/01.mp3 …                                │   └── Sherlock Holmes/
│   └── CD2/01.mp3 …                                │       └── 03 - The Hound of the Baskervilles/
├── Storm - Der Schimmelreiter.m4b            ──►   │           ├── The Hound of the Baskervilles.m4b
├── _fertig/   processed originals                  │           ├── cover.jpg · desc.txt · reader.txt
└── _failed/   with FEHLER.txt                      │           └── metadata.json
                                                    └── Theodor Storm/Der Schimmelreiter/…
```

1. **Wait.** Every folder or file in the inbox is one book. It is processed once nothing has changed for a while
   (`SETTLE_SECONDS`, default 2 min) and no `.part`/`.crdownload` files are left. A folder with several book folders
   (`Series/Volume 1`, `Series/Volume 2`) becomes several books.
2. **Create the M4B.** Each file is encoded to AAC in parallel and then joined without re-encoding – one chapter per
   file (or the chapters a file already has). AAC sources are copied, a single M4B is taken over as is.
   **Quality** (`AUDIO_QUALITY`): radio plays (detected from title, genre, release name or a cast of narrators) get
   more bitrate than readings – `standard` 128k/192k, `high` 160k/256k (default), `original` up to 320k and keeps
   lossless ALAC. Never more than the source has. Dolby Atmos / E-AC-3 is always packed as is, never mixed down
   (the Audiobookshelf web player may not play it; most apps do). Chapters behind the end of the file are dropped.
   Own chapters: put a `chapters.txt` (`00:01:02.500 Title`) into the book folder.
3. **Match on Audible.** Searched by folder name or album/artist tags in the chosen store (`AUDIBLE_REGION`);
   an ASIN in the name (`… [B0ABCDE123]`) is used directly. Only clear matches are filed automatically.
   Everything else waits under **To review**, where you can
   * accept a match or **edit** it first,
   * search again, also in another Audible store,
   * paste a **link from Audible, BookBeat, Thalia or a publisher** (Penguin, Argon, Der Audio Verlag, Hörbuch
     Hamburg, Penguin Random House, Penguin UK) – the details are fetched automatically,
   * or enter everything yourself.

   Books that exist nowhere: put a `metadata.yml` (beets-audible format) into the folder.
4. **Tag & file.** Chapter names come from Audible when your own are only “Track 01” and the runtime fits.
   The library path follows `FOLDER_TEMPLATE`, default `{author}/[{series}/][{series_position:2} - ]{title}` –
   `[ … ]` disappears when empty, `:2` turns volume 3 into `03`. Existing folders are reused even when spelled
   differently (`E. T. A. Hoffmann` = `E.T.A. Hoffmann`, `Doyle, Arthur Conan` = `Arthur Conan Doyle`,
   `Mueller` = `Müller`). Originals move to `_fertig` (or are deleted) and stay there for 30 days – the period is set
   under *Inbox & library*; failures go to `_failed` with an explanation and a **Retry** button.

Filed the wrong book? **Correct** takes it back out of the library into the review list.

### Upload (e.g. from CD)

A ripper such as [Exact Audio Copy](https://www.exactaudiocopy.de/), [fre:ac](https://www.freac.org/),
[XLD](https://tmkk.undo.jp/xld/index_e.html), [whipper](https://github.com/whipper-team/whipper) or [abcde](https://abcde.einval.com/) turns each CD into a folder of tracks (`CD1`,
`CD2` …, often named `Track 01`); a purchased MP3 download usually arrives as a ZIP with dozens of files. Both are
what the inbox is made for: put the folder in as it is.

Audiobooks you own – say ripped from CD – can be uploaded right in the browser: *Audiobooks → Inbox → **Upload***.
Drag in or choose one folder per audiobook, ideally "Author – Title", sub-folders `CD1`, `CD2` … welcome; single files
work too (then enter the name). Characters a Windows share cannot hold (`? : * " < > |`) are replaced in names. Hörwerk takes audio files, covers, cue sheets and `chapters.txt`/`metadata.yml`;
everything else is skipped. The **content** is checked too: an `.exe`, a PDF, an archive or a script renamed to `.mp3`
is refused.

The files first go into a hidden folder and are moved into the inbox in one step after the last one – then the usual
way starts without waiting: folder name and tags → Audible → M4B with chapters → library. Up to 4 GB per file;
abandoned uploads are cleaned up after a day. Admins only.

### Library view

**Audiobooks → Library** lists every book in the library with a search over title, author, series and folder. Each row
shows how the book was read – the author, further names from tags and folders, the folder and the format – which is
also what the duplicate check and the search use. Covers come from `cover.jpg`/`folder.jpg` in the book folder or from
the picture inside the audio file; books without one get a generated tile.

**Clean up** (in the *Library* box) deletes `desc.txt` and `reader.txt` from every book folder that has a
`metadata.json` – after showing how many there are. Everything in them is also in `metadata.json` and the M4B tags;
Plex never reads them, Audiobookshelf only when `metadata.json` is missing. Audiobooks, `cover.jpg` and folders without
`metadata.json` stay untouched, symlinks are not followed. New books no longer get the two files.

**To tidy up** (admins): Hörwerk looks at every book once, locally and without changing anything, and shows five tiles
with a number each – *Chapters* (names repeat the title, say nothing or are missing), *Details* (cover, year or narrator
missing), *Match* (not linked to Audible, or another edition: the length differs) and *Badly rated* (Audible rating
below 3.4 with at least 20 votes) and *Duplicates* (books that are in the library more than once: same ASIN, same author
and title, or same series and volume – another reading, such as a radio play next to the reading, does not count; each
copy names the folders of the others and can be ticked and deleted, M4B or not). A tap shows only those books, a second tap all again. Every book in a tile says why it is there (for *Match* e.g. both lengths when the file is much
shorter or longer than the linked Audible edition). What *Match all …* or *Complete all …* cannot settle stays until it is left as it is
(*Leave as it is (N)* in that dialog, or *Fine as it is* in the book's "⋯" menu) or matched again.
Under *Chapters* only names with something wrong are listed (the title repeated, a bare track number, a catalogue id, no
name); other spellings such as "1. Kapitel" are not, though the preview offers the tidier form for any book you tick.
*Fine as it is* there is about the chapters only, and an own cover does not settle them. What Hörwerk can settle by itself it settles first: books without an Audible link are looked up in the background, and where
the edition is sure (runtime within about 4 % and a fitting title) the ASIN and the missing details including the cover
are written into the M4B. From a match rate set in the settings (*Take over uncertain suggestions by itself from … %*, `LIBRARY_AUTOFIX_MIN`, `0` = never) it also
takes over a suggestion whose length fits. The tiles show only what stayed open. Switch off with `LIBRARY_AUTOFIX=false`. The check and
Audible's data run by themselves in the background (after every library scan, only what is missing); the ↻ looks at everything again.
Sorting is by author, title, date, ★ Audible rating and (admins only) condition; the active key shows an arrow, a
second tap turns the direction around. Everything else a book offers is in its "⋯" menu.

**Selection:** the tick on the cover picks a book, *All (N)* every match of the search and the filter. For the selection
there are *Chapters* (preview), *Add* and *Delete*.

**Folder** (a sixth tile, admins): books whose folder is named or placed wrong – a translator among the authors, a
heap such as "Div", author and title in one folder. The preview shows where each book is and where it would go; what
cannot move comes first and says why (something is at the target already, or author and title are swapped in the book's
details – then *Match again*). Only the ticked books move, never over anything. Moving many takes a while on a network
share: it goes on in the background when the window is closed and over a restart, and the tile area shows how far it is.

**Own cover** (in the "⋯" menu of every M4B book): your own picture (JPEG/PNG) for books nobody offers a cover for. It becomes
`cover.jpg`/`cover.png` in the book folder and the picture inside the M4B; all other tags stay.

**Complete details** (selection bar): shows per book what Hörwerk can add where it is sure about the edition (ASIN, or
a close match of title, author and length): year, narrators, publisher, series, description, cover. One click adds it
for all; only gaps are filled, what is there stays.

Rewriting tags, chapters or the cover never moves or renames a book; the temporary file is hidden while it is written,
and *Newest* keeps the date a book was first seen. The book's files and folder keep their modification dates too (a
new file, such as a cover, gets the book's date) – with Plex once it has read the new files, since Plex skips a
folder whose date did not change.

**Audible data** (independent of the condition): Hörwerk fetches the listener rating and the runtime of the
books that have an ASIN, slowly in the background, and keeps them for a month. The library can then be sorted by
**Audible rating** (worst or best first) – exactly by the number shown; ratings with fewer than 5 votes follow the
others, books without a rating are last. If the
file's length is far from Audible's runtime (more than 8 % and 5 minutes), the finding *Length differs a lot from
Audible* appears – usually another edition.

**Real chapter names:** if renaming would only leave "Chapter 7", Hörwerk first looks online: Audible's chapters (same
length ±2 %, same number of chapters, names that say something) or the track titles of the CD at Apple Music (same
number of tracks, every chapter starts where the track before it ends, total length ±3 %). Only then it numbers. The
preview says where a name comes from.

### Downloads with several volumes

A download like `Author-Series 01 - 07-…` is a **pack**: every volume folder becomes its own book – merged, matched
and tagged separately, with author and volume number from the release name. Folders such as `01 - Title`,
`02 - Title` are volumes; `CD1`/`CD2`, `Disc 1`, `Teil 1` or plain `01`/`02` stay parts of one book.

* In **Search**, a pack shows its volumes and which of them you already own. **Download** asks which volumes you
  want – owned ones start unticked. Only the chosen volumes are converted; the others are put aside unconverted.
* Packs that did not come through the search: volumes already in the library are skipped automatically – by series
  and volume number, or at the latest when Audible recognises the book, always before converting.

### Avoiding duplicates

The library is scanned at start and every few hours (*Settings → Inbox & library*, also "Scan now" and the one-off
cleanup of `desc.txt`/`reader.txt`) – including older MP3 folders, recognised
by ASIN, tags or the folder structure. If a new book is already there (same ASIN, same author + title or same
series + volume), you decide: **Discard**, **Replace old** (the old version moves to `_ersetzt` in the inbox) or
**File additionally**. `DUPLICATES=skip` or `keep` decides automatically.

A scan never forgets books because the storage is away for a moment: a library folder that is missing or cannot be read
changes nothing, what lies in a folder that cannot be read stays as it was, and a library of ten or more books of which
a tenth at most is left is taken for "not mounted". The settings say so; if it really is meant to be like that, press
"Scan now" twice. A book that is ready meanwhile waits: it is filed as soon as the library is back.

The check is tolerant on purpose: the narrator in the artist tag, "Author - Title" album tags, "Author - Title" folder
names and release names without the author (for titles of two words or more) all still match. In **Search**, a
search term that matches a book you own shows “Already in your library” above the results.

### Turning old MP3 books into M4B

**Audiobooks → Not an M4B** lists every library book that still consists of single files. Select books, click
**To M4B**, optionally adjust chapter names first (**Chapters & names …**, also renames the source files to
`01 - Chapter.mp3` if you like).

**Old files afterwards** is chosen right next to the button: *move to `_ersetzt` in the inbox* (default) or *delete*.
Either way nothing is touched before the new M4B is in place: the old folder is set aside (renamed, hidden) and only
deleted or moved once the new book is filed; if filing fails, it comes back unchanged.

Chapter names under *automatic* are cleaned for the whole book: text every track repeats (the book title,
“(2012)”, “Title - ”) is dropped, and tracks that are only numbered become “Chapter 1, 2, 3 …”. Real chapter names stay –
also dates, years, times and the parts of a book (“3. Mai”, “1848”, “Teil 2”); a track number in front of a name is kept as
“01. Name”, tracks of several discs as “2-01. Name”.

### How Audible is searched

A book is searched with its tidied title and the **first** author, kept short enough to edit in the review's search
field. While no hit fits (by title or length), Hörwerk tries shorter searches – among them the title without its
subtitle, with and without the author – and ranks everything found together: at most 8 searches for one lookup (in the
background 4 once there are hits). What you type into the search field yourself is searched as typed.

### More metadata sources

If Audible is unreachable and the ASIN is known, the same data comes from **Audnexus**. If Audible finds nothing,
**Apple Books** and **Open Library** are asked; those matches have no runtime or narrator, so they are never filed
automatically. If Audible finds nothing or only weak matches (works that exist only as a CD), Hörwerk also asks the
**German National Library** (open SRU interface, audio media only), **Apple Music** (albums, with cover and the
sum of the track lengths as runtime) and the audiobook publishers' own pages: **penguin.de** (Penguin Random House –
der Hörverlag, Random House Audio), **Argon**, **Der Audio Verlag**, **Hörbuch Hamburg** and, for English books,
**Penguin Random House** (US) and **Penguin UK**, with the publisher's own cover, series volume, narrators and runtime.
For an ISBN the publishers of its language are asked directly. Their matches have a runtime;
they are filed automatically only when title, author and runtime fit very closely, otherwise they are offered for
you to pick. A match without a cover borrows the cover of the same work (same title and author, same volume) from
another source. Switch off with `METADATA_FALLBACK=false`.

**Asking politely.** These catalogs are public services, and Hörwerk treats them that way. Every request keeps a
distance to the one before, depending on who is waiting for it:

| | someone waiting on a page | new books in the inbox | background work |
|---|---|---|---|
| Audible | 0.25 s | 1 s | 6 s (600 an hour), at most 5000 a day |
| Audnexus | 0.5 s | 2 s | 10 s (360 an hour), at most 2000 a day |
| BookBeat | 0.5 s | 2 s | 15 s (240 an hour), at most 1000 a day |
| MusicBrainz | 1.1 s for everybody (their rule: one request per second) | | |

Background work is everything nobody is waiting for: ratings and runtimes of the library, the self-tidying library,
followed authors, the Discover lists, repeated searches for requests. Once a day's share is used up, it waits for the
next day. Ratings are looked up again after one to two months, spread over the titles, so a big library is not asked
about all on the same day; a book the tidy-up could not settle is looked at again after two weeks, then after four,
eight and at most every three months (at once when its files change).

### Audiobookshelf

* Next to every book there is a `metadata.json` in Audiobookshelf's format (title, authors, narrators, series,
  genres, description, ASIN, chapters) – `WRITE_ABS_METADATA=false` turns it off.
* Optional, under **Search → Set up**: address and API token of Audiobookshelf. After new books are filed, the
  library is rescanned there – useful on network shares where its folder watcher misses changes. When Hörwerk itself
  takes a book out of the library (a library book converted to M4B or replaced by a better copy, a book deleted or
  taken back for correction), its Audiobookshelf entry is removed once Audiobookshelf itself lists it as missing,
  instead of staying behind – only the entry, never files; a folder that is back by then keeps its entry. A folder
  that was only renamed (other data, a better match) is followed by Audiobookshelf: the entry stays the same book and
  keeps its place under *Recently added*. Folders deleted by hand are left alone (Audiobookshelf's own *Remove items
  with issues* clears those). The API token needs the right to delete.

### Plex

Optional, under **Search → Set up**: Plex address (e.g. `http://192.168.1.10:32400`), token and the audiobook library
(chosen automatically when testing if it is clear which one). After filing or converting, Plex rescans that library.
Without a chosen library nothing Plex reports counts as heard – it would include music and films.

**Reworked books stay where they were:** a book whose chapters, tags or cover Hörwerk rewrote, or that it filed anew,
is not new. When Plex dates it as just added after the scan, Hörwerk puts back the date the book first came into the
library (album and track, in music libraries). Only books that are really new show up under *Recently added*.

**Converted books showing up twice** (M4B and the old MP3s): Plex keeps entries of removed files as “unavailable”
until its trash is emptied. Tick **Then empty the library's trash** – after the scan Hörwerk empties the trash
of this one library, and the old MP3 entries disappear.

Token: in Plex Web open any item → **…** → **Get Info** → **View XML**; the value after `X-Plex-Token=` in the address.
