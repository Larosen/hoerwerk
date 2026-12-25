# Changelog

What changed in each version of Hörwerk. Every version is also a tag (`v1.0.0`), a GitHub release and an image
(`ghcr.io/larosen/hoerwerk:1.0.0`); `latest` is always the newest one.

## Unreleased

### Added
- **No monthly limit for one person:** *Unlimited* can be chosen for an account, an invitation and a new account – until now only admins had no limit.

### Changed
- **The monthly limit says what applies:** an account without a limit of its own shows *Default (5)* with the real number instead of an empty field that looked like "no limit". The choice is now *Default*, *Unlimited* or *Own limit*, and the list of invitations names the limit each one gives.

## 1.4.1 – 2026-12-24

A thorough repair: no audiobook gets lost when something goes wrong halfway, the server keeps answering whatever a disk,
a share or another service does, and what you decided about a book stays decided.

**Before you update:** if you use Plex, choose its library under *Settings → Audiobookshelf & Plex* – without one, nothing
from Plex counts as heard any more.

### Added
- **Small covers ahead of time:** after a library scan the missing small copies are made quietly, so the first look at a big library does not wait for them.
- **Keep the series when matching anew:** every hit of a correction has a tick *Keep series: …, volume …* (ticked when the hit names no series), and the own-details form shows the series and volume the book had. *Match anew* for several books no longer takes a sure hit that would drop the series – it waits for you. A book that is only converted stays in its series.
- **Moving folders goes on in the background:** moving many books shows how far it is, the window can be closed, it goes on after a restart, and books that could not be moved are named at the end.
- **Folder preview:** books that cannot move come first and say why, and one switch ticks or unticks all the others.
- **A *Folder* task under *To tidy up*:** it lists books whose folder is wrong because of how another tool named it – a translator among the authors, a Windows short name ("NEBOA1~T"), a stray backslash, a heap like "Div", or author and title in one folder. A preview shows where each book is and where it would go; only the books you confirm are moved, and nothing is ever overwritten. *Fine as it is* takes a folder off the list for good.
- **Notifications over Telegram:** beside ntfy or instead of it, through a bot of your own. *Settings → Notifications* leads through it, *Find chat* spares you looking up the chat ID, and everyone can enter their own chat under *Account* to hear about their requests. A wrong token, a blocked bot or a moved group is said in words; when many messages come at once, they wait for Telegram's pause instead of getting lost.
- **One ASIN on two different books is reported** under *Match*: "True Crime Neuseeland" and "True Crime Neuseeland 2" cannot both be the same title at Audible.

### Changed
- **“Select all” ticks right away:** no question before ticking; deleting still asks.
- **Statistics sizes:** the page takes them from the library index instead of measuring every folder; while the first scan is still counting it says so and fills them in. A size now counts the book's audio files.
- **The import of settings checks what saving checks:** the public address, debug logging and the rule "Admins need a second factor" behave the same. A field this server cannot take is named after the import; everything else comes in.
- **Book details without the shop:** when Audible no longer carries a book of your library, the details say so (instead of “could not be loaded just now”) and show description, narrators, year, publisher and length from the files – also when the shop is only unreachable.
- **A file that cannot be read now stops the book:** it is named at the job instead of being left out quietly (an
  empty 0-byte file counts too). Files that hold nothing but tags, or have no sound and are tiny, are still skipped.
- **A shortened M4B is never filed:** if the result is clearly shorter than its parts (a cut-off download), the job
  fails and the originals stay.
- **Plex needs a chosen library:** without one, nothing Plex reports counts as heard any more (before, music and films counted as audiobooks). The account page, the statistics and the Plex settings say so. The statistics now also show which media server could not be asked.
- **Monthly limit:** books that arrived keep counting when their request is deleted from the list.
- **Family accounts** no longer receive server folder paths with their requests.
- **A fixed image version stays what was released:** `:1.4.1` is only renewed with security updates. Until now such a
  name moved on with every change made after the release.
- **Clearer words and narrow screens:** “Select all 2” instead of “All (2)”; the dialog of “Match all …” is named like its button; the sort bar of the library is complete on a phone, the header no longer breaks into three lines beside the side bar, and the tick on a cover in the shelf view is smaller.
- **Chapter preview:** when reading the files takes a while, it says so.
- **Small covers in lists, shelf and detail view:** the server sends them at 300 or 600 px instead of in their original size (often several hundred KB each), keeps the small copies in `/config/thumbs`, and the browser keeps them until the cover changes. Until a picture is there, a coloured tile shows in its place.
- **The task "Folder" is much quicker** in big libraries on network shares: the tile, the list and the preview look at each folder once.
- **Asked before a saved key is lost:** when a new address of Audiobookshelf, Plex, SABnzbd, an indexer, ntfy or the sign-in provider would delete the stored key, token or secret, the page asks before saving. Writing the same server differently keeps it.
- **The list of audiobook jobs is small:** it was sent whole with every change and every percent of a conversion – about 2 MB with 200 finished jobs, on a phone too. It now holds what is open and the 25 finished last (*Show more* brings the others), without the hits and files only an opened job shows; a running conversion sends just its numbers. In a test with 200 finished books that is 27 KB instead of 1.7 MB. All longer answers of the server are sent compressed as well. What is open now stands above what is finished.

### Fixed
- **One slow page no longer holds up all the others:** putting together a list of a big library on a network share could stop the whole server for seconds – pages, covers and the answer to the proxy's health check. Whatever may wait for a disk now runs aside; everything else is answered meanwhile.
- **The health check is always answered,** also under load.
- **Many covers at once** wait for each other instead of taking the places of the rest of the page, and a request that finds no place waits a moment before it is turned away. When requests are turned away, the log says so.
- **Signing in** has places of its own on the server, so neither side waits for the other when a lot is going on.
- **The daily copy of the database** no longer makes pages wait.
- **A download recognised by the lengths of its tracks no longer stops the whole server** – and again after every restart.
- **The last copy of a book stays:** a restart while a corrected book is being filed, two converted copies that name each
  other as the one to keep, a share that drops while tags are written, and corrections begun under 1.4.0 no longer cost a
  book. A book that is put back waits until another one is filed at its place.
- **"Try again" after a book could not be put back** asks what it is instead of filing it as "Unbekannt/Unbenannt".
- **"Wrong release" on a book taken back from the library** no longer deletes a new download of the same name; the request
  searches on, and the new download gets a job of its own.
- **Deleting a request really stops its import** and removes the download, as the question says.
- **"Replace" finds a book whose folder was moved meanwhile,** and a filing that fails no longer takes the old book out of
  the list until the next scan.
- **"Fine as it is" stays with the book it was said about,** also when another book is filed at its old place.
- **Year, genre and publisher of the files are kept** when a book is entered by hand or filed by its tags.
- **The task "Folders" also finds a Windows short name on the author's folder.**
- **Sorted by author** also where the first folder is no author ("Div"), volume 99 comes before 100, and "Ö" stands
  beside "O".
- **While the library is away, moving and deleting say so** instead of calling the books gone.
- **Finished and cancelled jobs keep their cover.**
- **Back closes what is open:** the browser's or phone's “back” closes the book sheet or a dialog (a question above the sheet first) and stays on the page, instead of leaving it.
- **Clearer tidy-up previews:** “Add details” and the chapter preview name books by their title instead of the folder name, and point to the menu's “Look for a better one” and “Match again”.
- **Cancelled is not an error:** a cancelled job is not counted under “Errors”, says so once, and a book of the library is reported as unchanged; its card shows the title, the path below. “Back into the library” says that the book goes back.
- **Upload with empty files:** they are named before anything is sent, and you decide whether to upload without them. A failed upload says that nothing was uploaded; “file is empty” and “file is too big” are separate messages.
- **Small display faults:** the “loading failed” box spans the whole shelf instead of one cover column, long titles in the list end with an ellipsis, the second-factor code hint is no longer cut off, “Originals:” is translated, and one of something is written in the singular (“1 error”, “1 chapter”).
- **Cancelled jobs can be taken off the list all at once,** and the ✕ of a question no longer covers its text.
- **A job that locks itself or runs into a bug fails with a word in the log** instead of standing still and taking the
  server along.
- **A storage hiccup no longer empties the library:** a missing or unreadable library folder changes nothing, books in folders that cannot be read stay as they were (with the date they were added), and a library of ten or more books of which hardly any is left is taken for "not mounted". The settings say so; if it really is meant to be like that, press "Scan now" twice. A book that is ready meanwhile waits until the library is back, instead of being filed into the empty mount point.
- **Statistics with a media server that does not answer:** waited for once instead of once per account, left alone for a moment afterwards, and the last known history is shown with its date. Family members are told about their own server too.
- **Plex listening time:** a track length that could not be read is asked for again instead of counting as nothing for good.
- **Statistics:** deleted accounts are no longer counted as accounts; another period or account no longer shows the old numbers under its heading, and a late error of the previous one no longer appears.
- **A provider that cannot be reached changes nothing:** if reading the user information fails, signing in says so; nobody loses their admin rights and no account is created under a stand-in name.
- **Guesses at passwords, codes and invitation links are counted one by one,** also when they arrive at the same moment; a family signing in at once is not blocked. A wrong code under *Account* counts like a wrong password.
- **An empty field is no failed sign-in:** it is marked, and nothing is counted.
- **"Stay signed in" no longer ends after 30 days** although Hörwerk is used daily.
- **Live updates end with the session:** after signing out, a new password, disabling an account or changing its role.
- **Upload:** names with `? : * " < > |` are accepted (those characters are replaced), a folder ending in `.part` is no longer lost, and a refused file says why.
- **The log page no longer shows lines twice** with debug logging on.
- **Accounts created by single sign-on can switch their second factor off again** (with a current code).
- **Leaving a page while it is still loading no longer causes a script error.**
- **A match chosen by hand stays chosen:** the book no longer returns to the *Match* tile right after filing because of a missing ASIN, another length, year or narrator – also when a restart came in between.
- **"Fine as it is" goes along:** matching a book anew no longer forgets it. A book deleted or replaced as a duplicate takes these decisions with it, so another book at the same place does not inherit them.
- **A library check started while one is running** is no longer dropped: it looks once more at what came in between.
- **Same ASIN names the other book:** the finding says which book shares the ASIN and opens it; where the length shows which of the two fits, only the other is reported, and *Match anew* that finds nothing to change clears it.
- **“Re-match” finds books with many authors and long subtitles:** it searches with the tidied title and the first author, like “Add missing data”, and the search field on the review card stays short enough to edit.
- **Wrong hits no longer end the search:** while no hit fits by title or length, shorter searches are tried (without the subtitle, without the author), and a book whose title matches without its subtitle and whose length is exact ranks first. What you type yourself is searched as typed.
- **Deleting or correcting a book no longer takes other books along:** with loose files beside book folders, only the
  loose book's own files are deleted, moved or converted. The gentle conversion leaves loose files in the library's
  own folder alone.
- **A book taken back ("Korrigieren", "Falsche Fassung") is no longer lost:** cancelling, removing, ignoring,
  discarding or a failed filing puts it back where it was, with its sidecar files and dates – also after a restart.
  If its place is taken meanwhile, it goes into a folder "… (2)" beside it. The page offers "Back into the library".
- **"Replace" that fails leaves the old book in place:** it is set aside only right before the new one takes its
  place. An old copy that cannot be put away stays in a visible folder instead of a hidden one.
- **A new book never goes into the folder of a multi-CD or FLAC/OGG/Opus book.**
- **A failed track rename leaves every track its name;** tracks hidden by an interrupted rename come back.
- **An original that cannot be cleared away is said at the job** and not imported again and again.
- **Moving across disks checks and syncs the copy** before the source is removed.
- **A filed book is no longer shown as failed** because metadata.json could not be written.
- **Reading the files again keeps what you set** ("keep own cover", the own title, a kept wrong download).
- **Chapter times of HE-AAC parts taken over without re-encoding are no longer half as long.**
- **An interrupted filing is put right safely:** recovery can run twice, and waits while the library share is not
  mounted.
- **Fetching a book back across disks no longer makes the audiobook pages wait.**
- **"Abbrechen" while filing says what happened:** a book that is already filed is shown as done.
- **Discover keeps its lists when Audible is away:** "For you" is no longer replaced by an empty list, a reviewed book whose lookup failed is asked again at the next run instead of being kept as "no audiobook" (and a match found earlier stays), and a genre subcategory that was once empty comes back.
- **"Not interested" twice in a row:** both books stay hidden.
- **Discover keeps looking** for a list that is still being put together, even after a failed request.
- **Current details:** the book details no longer show what was true hours ago about "in the library" and "requested".
- **LibriVox:** two people fetching the same recording no longer write into one folder.
- **Large Audiobookshelf libraries:** the listening history no longer fails with "answer too large".
- **Library data in English:** titles Audible does not know no longer end the run as if Audible were not answering.
- **Plex trash:** if emptying it is refused, reworked books still get their dates back and new covers are still uploaded.
- **A failed import no longer stops a request:** an old failed or cancelled job kept blocking every release that followed.
- **No double downloads or lost decisions:** a search running for minutes no longer undoes a decline, a blocked release or a delete made meanwhile, and two clicks send one download.
- **Waiting and declined requests:** family accounts cannot start a download for them, and a failing import no longer approves a waiting request.
- **Blocked releases stay blocked** also when their names have characters such as `:` or `?`.
- **SABnzbd not answering or a long queue** no longer gets a good release blocked; a request deleted meanwhile says so and its download is cancelled later.
- **Ask again:** a book whose request failed, or that is no longer in the library, can be requested again, and the button is back right after deleting a request.
- **Indexers on their daily copy** are asked directly again until a request's first search has been answered.
- **Follows with more than 60 new books** are requested in portions instead of never.
- **Release search:** picking a result no longer fails with "expired" in the middle of a long search; an indexer that was unreachable once keeps its audiobook categories.
- **Covers come back after a short outage:** a picture that failed to load is tried again by itself.
- **Numbers and lists keep up:** a failed reload is repeated, changes made while another page was open show on return, and a tile, its button and its list name the same number.
- **No old list under a new heading:** switching tidy-up task, search, discover tab or log level removes the previous entries and their ticks at once.
- **Long titles in dialogs wrap on a phone** instead of being cut off; the card of a book that was matched already shows its title and cover.
- **Small things:** the number on the tab “Library” also shows while “Jobs” is open, and the star line in Discover is no longer indented.
- **Cover version of a freshly filed book:** its cover address now changes with the picture from the start.
- **Better folder proposals:** a heap such as "Div." beside a real author is no longer proposed as a place, directors and producers are no authors, an editor alone no longer keeps "- editor" in the folder name, the series is not named twice, and a book's own folder is not taken for the author's.
- **Author and title swapped in a book's details** are no longer guessed from: the preview says so and offers "Match again".
- **Password managers leave the key fields alone:** they no longer fill the login into keys and tokens of the settings, so no false "unsaved changes" question comes up.
- **What is no address is refused:** a bare word as the address of a service is reported at its field and nothing is saved – before, it was stored and the token deleted.
- **Indexer key field:** its placeholder is no longer cut off.
- **"Hörwerk was updated" also appears for a new build with the same version number** (images of the main branch).
- **The language no longer jumps back** when it is changed while the server works on something in the background.
- **A part of a book is no sure hit:** "… Buch der Unruhe 1" was loaded by itself for the whole book (18 % shorter). A release that numbers the title of a book without a volume now waits for you ("Part 1? Please take a look"), and the list says when a release is from another year than the book.
- **The review card says why it asks:** the reason ("runtime differs by 18 %") was overwritten by "n possible hits", and the first hit was highlighted all the same. The reason now stays on the card, and *Accept* is only highlighted when nothing speaks against the hit.
- **No hidden consequences on a download for a request:** *Cancel* blocked the release and searched again without saying so. Such a card now offers only *Wrong release*; deleting or ignoring the download sits in the menu and says that the request blocks the release and searches on – which it now does at once, not six hours later with "never arrived in the inbox".
- **The workbench and the request lead to the open review:** a book waiting for your decision was missing in the workbench (only those with a request showed up, as "waiting"), and a click on it went to the library. Books waiting for you now come first, say *Waiting for you*, and open the review card directly; the request card offers *Review now* instead of the release list.
- **A push message opens what it is about:** "needs a look", "already in the library", "failed" and "filed" opened the audiobooks page at whatever tab was used last, and a download's message opened the search. They now open that very book or request (`/books?job=…`, `/requests?id=…`), downloads nobody asked for the list of downloads – also when you have to sign in first. If the book or request is gone by then, the page says so.
- **Open requests are searched once a day, not once per indexer:** with two indexers in feed mode each one's daily copy was renewed at its own hour, and every renewal searched all open requests again. All copies are now renewed in one pass.
- **Translators are no authors:** names that tags and folders mark as translator, editor or illustrator are no longer listed as authors of a book in the library.
- **"For you" no longer goes stale:** the personal lists are renewed daily in the background instead of only when somebody opens them, they show the date they were put together, and while a new one is made the page says that you still see the old one.
- **A book you have in another edition is no longer suggested** in *Discover* – also when the library's title carries the subtitle and the shop's does not.
- **"(Ungekürzt)" is no longer part of a title** in the library; the detail view shows it as the edition. A backslash left over from tags ("Name\") is no longer part of an author's name.
- **A failed job is shown as failed once its files lie in `_failed`:** it said so a moment earlier, so *Try again* could be pressed while the folder was still being moved.
- **An ntfy error in the system check** no longer says "ntfy: ntfy: …".
- **Unsaved settings are no longer lost silently:** leaving a settings page with changes – for another area or page, with *Back* or by closing the tab – now asks first.
- **Accounts on narrower screens:** *Password* and *Delete account* were cut off; where the table does not fit, each account is now a card of its own.
- **Indexer fields at laptop widths:** name, address and key were squeezed until they were unreadable. They now stack by the space they have.
- **Numbers follow the language:** ratings, file sizes and the download speed have a comma in German and a point in English; no speed is shown while nothing loads.
- **Tabs and menus:** *Jobs* counts only what is open, *To review* comes first while something waits, the tabs of the requests fit a phone (*Declined / failed* is now *Problems*), and the chosen settings area scrolls into view.
- **The log page really shows the last 3,000 entries** – it only got 1,000.
- **Search:** a series is offered above the hits only when title, series or author fit what you typed.
- **Followed names take the shop's spelling:** "Andreas gruber" becomes "Andreas Gruber".
- **Hits from the German National Library:** no more "von …" or a broadcaster as the author, no empty runtime, and the library is not named twice.
- The rating on the shelf is no longer cut off, and the settings no longer call the download sources "off by default".
- **Late answers no longer overwrite what you opened since:** in *Discover* (another tab), in the person and series windows, and in the list of requests, where a slow answer brought a deleted request back for a moment. *Following* also no longer shows the cards of the tab before.
- **The person window starts afresh:** the tick for automatic requests and the follow state of the person before no longer carry over.
- **Statistics count declined requests only as declined** – not as audiobooks asked for, nor towards languages and genres.
- **The system check no longer calls live updates broken** while the connection is still opening.
- **English interface:** reasons the server noted earlier are translated on the review card, in "Already in the library: … (same author and title)" and on the cards under *Following*.
- **On a phone** a long author name on a request card wraps left aligned, and long buttons on the card of a double wrap instead of running out of it.
- **The main menu between 780 and 900 pixels:** the items were stretched over the whole width and unevenly high. They stand below each other again, as on wider screens.
- **Books no longer come back under *Chapters* because the rules got better:** the check listed every book whose chapter names today's rules would write differently – "1. Kapitel", "Kap. 6 Das Kabinett" or "Chapter 1" are fine to read and were listed all the same (35 books in one library after 1.4.0). It now lists only what is wrong with a name: the book's title repeated, a bare track number, a catalogue id, nothing at all. The preview still offers the tidier form for a book you pick yourself.
- ***Fine as it is* works under *Chapters*:** the button was offered there, but the book stayed on the list. It is a decision of its own – about the chapters only, kept over restarts and updates; an own cover does not make it, and earlier decisions about the match are not extended to it.
- **Equal chapter names are only numbered when they follow each other:** "7 Uhr" on two days, "Der Junge" and "Bible John" taking turns or the same name for the first and the last chapter are names of their own and stay. When more than half of a book's names came up more than once, all of them were even replaced by "Kapitel 1, 2, 3 …". A name that ends in "Teil 1" gets no second part number.
- "Kapitel 13: (Alp)Traumjob" keeps its colon.
- The language for "Kapitel"/"Chapter" is no longer read from the words of a book's own title ("The German Wife").
- **"Vitamin C" and "Vitamin D" are two books:** titles by the same author that differ only in a single letter at the end were shown as *Duplicates* (with the suggestion to delete one), and a new one was taken for "already in the library".

## 1.4.0 – 2026-12-21

The search for releases and the names of chapters have been gone over from the ground up, each with a table of
books and names that every change is now checked against.

### Added
- **Volumes as they are really posted:** "Band 2 & 3" is a pack; a complete edition ("Die Tribute von Panem 1-3") is found as the pack it is.
- **A release that is too short for its bitrate is marked:** a name that says 128 kbit/s with a size for half the runtime is probably abridged or incomplete and is not loaded by itself.
- **Warm paper or linen:** under *Account → Display* everyone chooses the paper of the light colours for themselves – the warm, slightly yellowed paper as before, or a whiter linen. Like the colour scheme it is kept in the account (every device) or only on this device; the dark schemes stay as they are.
- **Podcast seasons told apart:** a season on Audible has no runtime of its own – it now gets the sum of its episodes, so the length decides between seasons (they all scored the same before). A file whose chapters (or files) are named after the episodes is recognised as the season that holds them ("Das Verlangen (2019)" is episode 1 of the Stern-Crime-Podcast's season 1). The library check now also notices a book filed as the wrong season by its length.
- **Track lengths as a fingerprint:** when the name says nothing (a comedy CD under the name of a book, albums of a series that are all about as long), the length of every track is compared with Audible's chapters – of the candidates of about the right length, then of the author's other works. Exactly one book whose chapters fit to a second or two is taken (e.g. a "Stenkelfeld" CD named after the book "Alles verboten" is recognised as the 1995 album).
- **penguin.de as a source:** the shop of Penguin Random House (der Hörverlag, Random House Audio …) is asked when Audible has nothing convincing, and for an ISBN. Its matches bring the publisher's own cover (600 px), series and volume, narrators, ISBN and runtime – so, like a CD from the German National Library, they are taken by themselves when title, author and runtime fit very closely. A penguin.de link can also be pasted into the search or the manual entry.
- **The audiobook publishers' own pages as sources:** Argon (Holtzbrinck), Der Audio Verlag and Hörbuch Hamburg (with Silberfisch) join penguin.de. For an ISBN all of them are asked directly (Argon's "Thomas-Mann-Box" is found by its number although the German National Library does not know it yet); when Audible has nothing convincing, Der Audio Verlag and Hörbuch Hamburg are searched by title, and a library record of one of their editions is completed from the publisher's page. Their matches bring cover, runtime, narrators, ISBN, series and volume, and are taken by themselves under the same strict rule as penguin.de. A link to one of their pages can be pasted into the search or the manual entry.
- **English publishers too:** Penguin Random House (Random House Audio, Penguin Audio, Listening Library …) and Penguin UK, with the same reader. For an ISBN only the publishers of its language are asked (978-3: the German ones, 978-0/978-1: the English ones); Penguin Random House is also searched by title.
- **Covers from the publishers in full size:** each picture service is asked for its biggest picture – Penguin Random House's page names a small one, its service has a 700-pixel JPEG of every cover; Argon's comes 1200 pixels wide.
- **Covers shared within a work:** a match without a cover (often the German National Library, whose cover service only knows the book trade's ISBNs) borrows the cover of the same work from another source – same title words, same author, same volume. A different volume never lends its cover.
- **The issuer is looked up right away:** in *Sign-in & security*, leaving the issuer field (or *Check*) asks the provider – a pasted address of the discovery document or one without `https://` is tidied up, a line says whether sign-in page and keys answer, and for Authentik, Keycloak, Authelia, Pocket ID, Zitadel and Kanidm the name on the button is filled in (for Kanidm also the client ID). Where no provider answers, the message says how the issuer of Authentik, Keycloak and Kanidm ends. The redirect URI has a *Copy* button.
- **Turned off, not forgotten:** *Turn off* takes the provider's button off the login page and keeps the details – *Save & check* turns it on again, with the stored secret. *Delete details* removes them.

### Changed
- **A release that may be another book waits for you:** when the name says more than the book is called, leaves the author out or does not tell the language, it is not loaded by itself. The request says why and offers *Choose a release*; meanwhile the search goes on for a certain one. Before, the card only said "nothing matching".
- **Fewer searches at the indexers:** the terms leave out signs and words that releases spell in several ways as long as the others are enough, so one search often does what took three. The same release at two indexers is listed once, also when they count its size a little differently, and the releases of the book itself come before the author's other books.
- **The selection bar follows the open task:** under *Chapters* it offers only *Chapters* (and *Fine as it is*), under *Details* only *Complete*, under *Matching* only *Match again*, and under *Duplicates* only *Delete* – the action the task is about comes first as the main button, and what belongs elsewhere is left out. Without an open task the bar offers everything as before.
- **Your own library first:** admins now start on *Audiobooks* (inbox and library), which is also the first tab. The README leads with tidying the books you already have – CD rips, DRM-free purchases, LibriVox, your own recordings – and names CD rippers whose output the inbox is made for.
- **Downloads are off on a new installation:** *Settings → Indexer & SABnzbd* has a switch, off by default; indexers and SABnzbd are only asked once it is on. Installations that already had indexers or SABnzbd entered keep working as before. With downloads off, a request is a wish: it shows as "Wished for" and is fulfilled when the book reaches the inbox; the search offers LibriVox alone, and the *First steps* card no longer lists indexers and SABnzbd.
- **License: no AI training.** The [license](LICENSE) now carries Additional Terms on top of PolyForm Noncommercial 1.0.0: Hörwerk's code, texts and design may not be used to train or evaluate AI models, nor to have AI systems rebuild substantial parts of it for other products; the rights for text and data mining are reserved (Art. 4(3) DSM Directive, § 44b(3) UrhG). Using a code assistant to work on Hörwerk or contribute to it stays fine.
- **Polite lookups:** every request to Audible, Audnexus, BookBeat and MusicBrainz keeps a distance to the one before – short when someone is waiting on a page, longer for new books in the inbox, and a steady trickle with a daily cap for background work (ratings, the self-tidying library, followed authors, Discover lists, repeated request searches). A library with thousands of books is looked at over days instead of in one burst. Ratings are refreshed after one to two months, spread over the titles; a book the tidy-up cannot settle is looked at after two weeks, then less and less often (at most every three months).
- **Settings tidied up:** *Sign-in & security* is a page of its own – the second-factor rule for admins, the blocked addresses and sign-in through a provider, which used to sit at the end of *Accounts*. *Inbox & library* is grouped into *Audiobooks: inbox → library*, *Matching*, *Filing* and *Originals & bin*, and the match rate for uncertain suggestions sits right under the switch it belongs to. In *Discover & requests* the own list of non-fiction authors rests while all non-fiction is shown anyway. While downloads are off, the *Downloads* page is left out of the settings and the note on stored keys under *Indexers & SABnzbd* waits until they are on; without SABnzbd the *Downloads* page offers *Set up* instead of empty tools.
- **A calmer look:** the filters of *Audiobooks* and *Requests* are tabs with their count instead of a row of pills. On the shelf, a book's menu sits on its cover and shows on hover or focus (always on touch screens), so title and author stand alone under the cover. The head of *Audiobooks* is shorter: the inbox line sits beside *Upload*, search, order and view share one row (on a phone the search has its own line). Request cards are no longer tinted by state – a coloured edge and a dot with the word say it, and once both kinds are there the list is split into *Running and waiting* and *Arrived*. Section headings (*Workbench*, *Keep browsing*, the groups of the system check) are set in the serif of the page titles instead of small capitals.
- **A tidy library shows only the books:** *To tidy up* shows only the tasks that have books, and disappears when there is nothing to tidy up and no check is running. The selection bar appears once a book is ticked or a task is open. *Done* is shown only when it differs from *Jobs*, *Jobs* only when there are any, and *Hide finished* only in the list of jobs (it used to stay visible over the library).

### Fixed
- **Release search finds the right book:** checked with 71 books as the shops list them and 276 release names written the way they usually are; of the first 139 names 66 were judged wrongly before.
  - A number that counts something is no volume any more: "… 128 kbps", "2 MP3-CDs", "14 Std.", "CD 01-12", "Kapitel 1-20" and dates used to end in "another volume" or "pack without this volume". The number in a book's own title ("Passagier 23", "Kind 44", "11/22/63") neither.
  - The title proper is enough: "Die 1%-Methode – Minimale Veränderung, maximale Wirkung" is found as "Die 1% Methode". Words written apart or together ("Acht Nacht"), one slip of the pen, "01" for "1" and remarks such as "Gesprochen von …" or "Das Hörspiel" no longer matter. Series and number alone ("Gregs Tagebuch 1") name the volume, and so do packs that only name the series ("Sneijder und Nemez 01 - 07").
  - Any of a book's authors counts, not only the first; "Jr.", titles and translators are left out. Radio play episodes and numbered series ("TKKG 072", "Perry Rhodan Silber Edition 176", "Bibi Blocksberg, Folge 100") are found although no release names their author.
  - A book's own words say nothing about the language: "The German Wife" is no German release, "Simone de Beauvoir" neither, and the German edition of "The Secret of Secrets" is found. Releases marked French, Italian, Spanish, Polish … are refused. The language an indexer files a release under is used when the name is silent.
  - An author who once read the book himself no longer rules out every release of it, and the year or narrator of an edition in another language no longer counts.
  - "gekurzt" (without the umlaut) is recognised as abridged; a book that only exists abridged may be loaded abridged.
- **Covers were missing at random:** every request announced an empty body, and one of the networks Amazon hands its pictures out through refuses that. In a test 27 of 60 covers arrived, now all of them do – in lists as well as in the M4B.
- **Release window:** the late answer for one book could replace the list of the next one, so *Download* would have fetched the wrong book. The other recordings of a title were never shown, though the window has a place for them. Blocking a release no longer costs a new search. While a download runs, the window does not offer a second one.
- **The downloaded folder is judged by the same rules,** so a right download is no longer blocked as "another volume" or "another language" because of its name.
- **Chapter names stay what they are:** "3. Mai", "5 Uhr", "Tag 1", "1848" and "1.2 Grundlagen" became "Kapitel 3", "Kapitel 5" …; the parts of a book ("Teil 2") became chapters; "Kapitel 1 - 5" became "Kapitel 1: 5" and "Chapter One Hundred" "Chapter 1: Hundred". Checked with 79 lists of names as files and tags have them.
- **More forms of track numbers are recognised:** "CD 1 - Track 01", "[01]", "#1", "01Prolog", a number behind the name, "1. Kapitel – …", "Kap. 1", "Kapitel 1 von 45", and discs that each start at 1 again. A chapter in two files is called "Kapitel 2 (Teil 1)" and "(Teil 2)".
- **Tidying chapters works for books in several M4Bs** and for folders with an MP3 beside the M4B; such books used to stay under *Chapters* for good.
- **Searching for a book:** hits that carry the typed words come first ("Der Schwarm" brought "Harry Potter" on place three), editions in other languages no longer show up when German or English is chosen, and "Die drei ??? 200" finds episode 200.
- **Renaming many books goes on after a restart:** the books still to do (chapters and details) were kept in memory only – an update in the middle dropped them without a word, and they stood under *Chapters* as if nothing had been asked. They are stored now, and the server goes on by itself after the start.
- **The library check notices files that are gone:** it looked at a book again only when its date changed. MP3s removed beside a newer M4B do not change it, so the book stayed under *Duplicates* for good, also after *Check again*. The number of files and the files found count now too. Every book is looked at once more after the update.
- **Chapter names are final after one tidy-up:** in rare lists (a number in front of a long name, or of one that begins with a number itself) a second tidy-up found something to change again.
- **Tidying up what is gone already:** a leftover or second file that was removed another way (by hand, by an earlier click) no longer ends in "0 files removed – not in the library" while the book stays under *Duplicates*: the book is looked at again at once and leaves the list. Likewise a chapter rename that finds nothing to change looks at the book again, so it does not stay under *Chapters* on an out-of-date result.
- **Books that kept coming back under *Details*:** *Add* wrote the ISBN of an edition only into `metadata.json`, not into the M4B, so the same ISBN was offered and "added" again every time while the missing narrator stayed a finding. The ISBN is now a tag of the M4B. When the matching edition names no narrator or year either (a feature made of historical recordings), the book leaves the list after *Add*, and what Hörwerk settled by itself no longer reappears for a while every two weeks.
- **Books that never left the *Chapters* task:** long chapter names that repeat were numbered "(Teil 1)" by one renaming and cut back to the same name by the next, with one more "…" each time. The part number now fits into the 80 characters, names that become the same only by cutting are told apart at once, and piled-up "………" go. The library is checked again once, so books the newer chapter rules find clean leave the list. A book with another book's folder inside its own (volume 5 dropped into volume 1) can be renamed: the other book's files no longer count as its own.
- **A new own cover shows in Hörwerk at once:** after *Own cover …* the library list and shelf kept showing the old picture from the browser's cache – the picture's address only changed with the audio file's date, which Hörwerk puts back after a rework. It now also changes with the picture file, to the millisecond, so two covers chosen one right after the other both show.
- **Own covers show in Audiobookshelf:** a cover set with *Own cover …* (or added by the tidy-up) landed in the folder and the M4B, but Audiobookshelf kept showing its stored copies of the old picture – it only drops them when a cover is set through its own API, not when `cover.jpg` is rewritten in place. After its scan Hörwerk now sets the new picture as the entry's cover (waiting until Audiobookshelf has read the file in), so the library shows it.
- **Own covers show in Plex:** Plex kept showing the picture it had chosen before. After its scan Hörwerk now uploads the new cover to the book's album (Plex shows an uploaded picture; the same picture again adds no new entry) and locks it, so a refresh does not swap it back. Plex offers no way to delete the older pictures from its list, neither in its interface nor in its API.
- **Sign-in through a provider no longer fails now and then for short names:** the random password of an account made on the first sign-in was refused by the password rules when it happened to contain the name ("max" is in a few of every thousand), and the sign-in ended with an error. It is drawn again until the rules accept it.
- **A new cover shows at once:** after uploading or replacing a cover the library kept showing the old picture for a day – the browser keeps covers that long, and the cover's address only changed with the book's date, which a reworked book keeps. The address now also follows the date of the picture file, and the picture keeps its own date when the book's dates are put back.
- **Better chapter names:** "MeinSchatz.ql", "Outro.2" and a domain such as "…-fuck-off.com" keep their dot (only scene-style names with two or more dots between words lose theirs). A name that is only counters once the book's title and series are cut ("01-01", "6--0001") is numbered "Kapitel N" instead of being shown as a number. A repeated name is numbered "(Teil 2)" instead of getting its position in front, and a position written in front by an earlier tidy-up ("9: Doppel-D") is taken off again. A long id after the title ("Der Sammler 103545913") is cut when every chapter has one, and the track number stays in front of what is left ("01. Der Sammler").
- **Chapter preview:** every book can be ticked off before the renaming is applied, and a book's whole chapter list (the unchanged names too) can be opened to judge the result.
- **Books without chapters are no longer offered for renaming:** the *Chapters* tidy-up task lists only books that have chapters to rename; a long book with none keeps its "No chapters" finding, but renaming could not help it.
- **Account and sign-in, rough edges:** an empty password change is refused at the field (and by the server) without counting as a failed sign-in, and an empty second-factor code asks for the code instead of blaming the phone's clock. A failed invitation or first-run sign-up keeps both password fields as typed. A monthly limit of 1.7 is refused (also for invitations, whose limit, validity and number of people now name the field) instead of being cut to 1. A password change keeps the length of the session in use (12 hours stay 12 hours). Dead invitation links have a brake of their own and no longer lock the whole address out of signing in. Requiring a second factor for admins is refused while your own account has none. The admin log reads in words ("Konto angelegt") instead of `POST /api/users`. The delete-account dialog no longer overflows and its red button is readable. Signing out one other device says when it fails. Everyone sees *How Hörwerk sees you*, and the own ntfy topic can only be saved when it was loaded and an ntfy server exists.
- **Resilience:** a failed sign-out says so and keeps you on the page instead of sending you back in; an ended session returns to the sign-in with a note and brings you back to the page afterwards; the warning that the live connection is lost now appears after 10 seconds even while the browser keeps retrying; a plain-text error or an empty answer is shown in words instead of "HTTP 500" or a script error.
- **Welcome text and wording:** the hint where to find *Search* matches the layout (bottom bar on a phone, top left on a wide screen), "an audiobook" in English, and an empty list of jobs no longer says there are no audiobooks.
- **Requests, quieter and clearer:** the detail column shows the state after you asked (no second *Request* button leading to an error); Downloads says *1 h 2 min* instead of `1:02:03` and nothing for a queued item; an empty name under *Followed* says what is missing; *Discover* shows placeholders while the genre list is slow; *From the reviews* gives one short error line; *Not interested* closes the book in the detail column; a failed action on a request reloads the list; the series and person dialogs stay open with the ticks when the request is refused; a request still awaiting approval is fulfilled when its book reaches the library; the request API refuses a negative running time and markup in the ASIN, and takes authors given as a string as one name; the *Last searched* line is shown in full on a phone; a request card no longer says *requested by* twice.
- **Own data for a book keeps what you typed:** when saving *Enter yourself* fails the dialog stays open with the error and every field; Enter in a field no longer closes it. The release date must be `YYYY-MM-DD` and the volume a number, so `31.12.2020` or `-3` are refused with a sentence instead of being filed.
- **Review search takes links:** a pasted Audible, BookBeat, Thalia or Amazon link in the search box of *To review* is looked up like in the own-data dialog instead of being refused with a developer note.
- **A re-dropped folder is picked up again:** after a duplicate was discarded, a folder with the same name in the inbox is a new job and no longer blocked by the cancelled one. *Delete from inbox* on a failed job now deletes the files in `_failed`.
- **One missing book no longer stops a batch:** *Reassign*, *Chapters* and *Add details* for many books process the ones that are there and name the vanished or no-book folders (they stay ticked) instead of refusing the whole call; the chapter batch refuses author folders.
- **No half-minute waits without internet:** a refused connection or an unknown name (a dead proxy, no internet) ends a lookup at once instead of being tried again after 1.5 and 3 seconds at every source – *Add details* for one book took 33 seconds offline and now answers in a fraction of a second.
- **Settings are checked before they are stored:** the settings form and the import refuse absurd numbers (a negative waiting time, a match rate of 80, a bin that empties after -7 days) by the same rules the form shows, in words that name the field as the form does – never the internal key – and at the field itself, which is marked and gets the cursor. A refused save stores nothing at all: not the notification part of the same page, not the Audiobookshelf part when the Plex address is wrong, not the settings before the faulty one; a refused import stores nothing either.
- **Settings pages send only what changed:** saving one section in an older browser tab no longer reverts what another tab saved; a secret left empty still means "keep". A late answer of an earlier visit no longer overwrites a value just chosen, the notification fields stay locked (with *Reload*) when the stored values could not be read instead of claiming "saved", and *Sign-in & security* shows the load error with *Try again* instead of an empty provider form. After a save the form shows what the server stored (a cleaned-up address, shortened author list), and after the tidy-up of desc.txt/reader.txt the two switches show as off.
- **Indexers and connection tests:** an indexer row with a name or key but no address is refused at the row instead of being dropped silently; importing from Prowlarr keeps rows and fields typed but not yet saved; a connection test only says "OK" when the answer is what that service sends (an HTML page from a wrong address says "does not answer like …"); results say in words what went wrong ("Wrong credentials", "Server error (500)") and name the service once; the library or section the test picked shows in the form at once; a key dropped because the address changed is announced, and its field no longer says "Saved". A capital scheme ("Https://…") is accepted for every address and stored in lower case.
- **Smaller things:** the path preview of an empty folder template shows the default it will use; "1 entry", "1 needless file in 1 book folder" instead of wrong plurals; SABnzbd's statuses on the *Downloads* page are shown in the language of the page.
- **Adding details and correcting many books:** *Add* for the ticked books (and *Match all …* / *Complete all …* on the tidy-up tiles) worked in the browser, one book after the other, and stopped when the page was closed or a phone locked its screen; every book also asked Plex and Audiobookshelf for a scan of its own. The server now adds the details on its own: *To tidy up* shows "Adding details 12/40", the counts fall with every book, a message says when it is done, and the media servers are asked once at the end. *Correct* for several books is a single request now, and a book that cannot be queued is named and stays ticked.
- **Inbox line in the chosen language:** after switching the language, the line under *Audiobooks* ("Nothing new", "2 new audiobooks") stayed in the old language until the inbox was looked at again.
- **Renaming the chapters of many books:** the renaming ran in the browser, one book after the other, and stopped when the page was closed or a phone locked its screen; nothing showed how far it was, and the *Chapters* count stayed where it was until the very end. The server now renames them on its own: *To tidy up* shows "Renaming chapters 12/179", the count falls with every book, and a message says when it is done (*Stop* ends it). *Apply renaming* during the preview now takes all selected books, not only the ones previewed so far – books the preview found clean are left out. A task with nothing left says so and leads back to all books instead of "The library is empty".
- **Audiobooks tabs:** with a task open (e.g. *Chapters*), the *Library* tab counted only that task's books (338 instead of 1131), and selecting them all hid *Delete* as if it were the whole library. With finished jobs hidden, *Jobs* still counted them and showed only "Nothing in this view"; it now counts what it shows and says that the finished ones are hidden. A finished job no longer shows where it was filed twice.
- **Umlauts from old collections are kept:** tags in an old Windows code page (all ID3v1 tags, and ID3v2 tags from older programs) used to turn "Känguru" into "K�nguru", so the shops found nothing and the search had to be corrected by hand. Hörwerk now reads such bytes as Windows-1252, or as DOS code page 850 where that clearly fits better. Folders and files whose names are stored that way (an old network share, a ZIP made on Windows) were skipped by the inbox and missing from the library without a word – they now get their UTF-8 name (the same letters; each rename is in the log) and are read like every other book. Names and tags from a Mac, which write "ä" as "a" plus a separate diaeresis, now count as the same letter in searches and when titles are compared.
- **Every source answers behind a proxy:** with `HTTPS_PROXY` set (a VPN container, a company proxy) only Audible could be asked – the German National Library, the publishers' pages, Audnexus, iTunes, MusicBrainz, Open Library, BookBeat, the *Discover* lists and LibriVox downloads failed with "Address not found (DNS)". They now go out through the proxy too.
- **Authors from the German National Library:** a collection whose record names only its editors came out with authors like "Hans Sarkowicz [" and "weitere] (Hg", or with none when the names were joined by "/". The editors now stand in for the author, and a live recording that lists its author only as a contributor ("Marc-Uwe Kling live, Die Känguru-Chroniken") now names that person as the author.
- **Setting up sign-in through a provider:** when something was missing or wrong, saving emptied every field and you had to start again; now the message stands at the field it is about (issuer or client ID) and everything typed stays. Saving the empty form said "Saved – the provider answers" – now it asks for the issuer, and "Saved" comes only once sign-in is really set up.
- **Reworked books are not "recently added" again:** renaming chapters, completing tags, a new cover or filing a book anew no longer makes it new in Plex and Audiobookshelf. After Plex's scan, Hörwerk puts back the date the book first came into the library (album and track). The book's files and folder keep their modification dates as well, so programs that go by the files' dates (a backup, a sync tool, a file manager sorted by date) do not take it for a new book either; a file that is new, such as a cover, gets the book's date. With Plex the dates go back once Plex has read the new files, since it skips a folder whose date did not change. Audiobookshelf entries of a renamed folder are only removed once Audiobookshelf itself calls them missing – before, an entry could go while Audiobookshelf was still scanning, and the book came back as a new one; now the entry follows the folder. Hörwerk's own *Newest* order keeps a book filed anew in its place too.
- **Security:** when the admin account from `AUTH_USER`/`AUTH_PASS` could not be stored at the start (database busy or damaged), the first-account setup accepted an empty setup code – anyone who reached Hörwerk could make themselves the admin. The failure is now logged, the setup code is shown as on a new install, and the setup never works without it.
- **A book twice in its folder is read once:** besides an exact copy of a big file, a second copy now also counts when it is the book as other files – its MP3s beside the M4B (the M4B stays), the same CD in a second folder ("CD1 (1)") – and a sync tool's "(1)" or "Kopie" of a single track. The library check finds them the same way.
- **An alarm when the files are far off the book:** when the files are twice as long as the book they clearly are (title and author fit), much longer (a broken file with a wrong length in its header) or much shorter (files missing), the job says so in red above the choices, nothing is taken without a look, and "Dateien neu einlesen" reads the folder again once it is tidied up. Before, only the single candidate said "Passt vermutlich nicht", and a library record without a runtime could still be offered as the best match.
- Sign-in through a provider asks only for the scopes the provider lists as supported – a Keycloak realm without a `groups` scope no longer turns the sign-in away.
- German National Library: a digital copy of a CD ("Digitale Übertragung", no ISBN of its own, so no cover) now gets the ISBN and cover of the CD it was made from; when both are found they are one candidate. Runtimes written in lower case ("circa 1440 min") are read too.
- Numbers that count something are no longer taken for a volume: "Jahrhundertstimmen 1900-1945 – Deutsche Geschichte in über 200 Originalaufnahmen" is not "Band 200" (also "100 Geschichten", "rund 50 Gedichte", year spans like "1900-1945").
- "Alle neu erkennen" now also applies what reading a download does today to books that were read before: a copy of a file beside the original no longer doubles the runtime, and a season folder with one episode's tags is looked up as the season.
- A book on two CDs whose tracks are all equally long (a rip split into parts of the same length) is no longer taken for the same CD twice: the second CD used to be left out of the M4B and was offered for removal in "Doppelt". A second folder now only counts as a copy when it holds the same files (a byte copy); a re-encoded copy is pointed out by the length warning of the job instead of being left out automatically.
- Publishers' pages: a runtime of "1 Stunde 12 Minuten" is read as 72 minutes (the singular "Stunde" was not understood, so it counted as 12).
- A chapter title with a carriage return or an invisible NUL character (from a file's tags or a shop) is no longer cut off in the M4B.
- **When a list cannot be loaded, it says so:** *Audiobooks → Library* and *Not an M4B* no longer stay on "Loading …" for good – the list shows what went wrong and *Retry*. *Settings → Downloads* no longer claims "SABnzbd is not set up" when only the list could not be fetched.
- **A bookmark of every page survives the sign-in:** */stats*, a person's statistics and *More* used to land on the start page after signing in.
- **A failed save no longer leaves a setting looking changed:** *Old files afterwards* (in *Not an M4B*) now shows what is really stored again when saving fails – it used to keep the new choice.
- **Network failures in words, in the chosen language:** "Connection refused (os error 111)" and the like now read "Connection refused", "Address not found (DNS)", "Connection lost", "Network or host unreachable" or "no answer (timeout)". A catalog or feed that cannot be reached is named by its address – Deutschlandfunk Kultur, Perlentaucher and BookBeat no longer report "Audible not reachable".
- **English pages without German leftovers:** the sources in *Settings → Log* are named in the chosen language, and notes written while German was set (a job's or request's last step, log lines, the last notification error) are shown in English, with their names and paths kept.
- **Clicking a label focuses its field:** the "?" of a help hint inside a label took the click (and the field's name for screen readers) in 14 settings fields, e.g. the folder template, Audiobookshelf library, invitation note and the sign-in provider's secret. The role and rights of each account in *Accounts* are named for screen readers too.

## 1.3.1 – 2026-12-07

### Fixed
- Empty sidecar files of other tools (`desc.txt`, `reader.txt`, `metadata.json`) no longer count as leftovers in "Doppelt" – Audiobookshelf reads them, and nothing is wrong with them. Only empty audio files (a broken-off download) and tool leftovers (`.tmp`, `.part`, `accessTest`) are offered for removal. Every book is checked once more.

### Changed
- Removing duplicate files and leftovers now names every file in the question and says plainly that the audiobook itself stays; the buttons say "Remove 2 files" instead of "Tidy up".

## 1.3.0 – 2026-12-06

### Added
- **Duplicates inside a book's folder:** the library check now also finds the same recording twice in one folder (a sync tool's "Buch (1).mp3", "(0000)", "Kopie": same length to the second, nearly the same size and the same bytes) and what tools left behind ("Buch.tmp.m4b", ".part", "accessTest", empty files). Such books appear under "Doppelt" with what is twice and what can go; "Aufräumen" moves those files to `_ersetzt` or the trash, as set – the book itself stays.
- **Which copy to keep:** of a book that is in the library twice, "Doppelt" marks the weaker copy for deleting – the better one is an M4B, linked to Audible, has a cover, is in better condition, or is newer. "Vorschlag auswählen" ticks all suggested copies at once; deleting stays a click of its own.
- **Admins are told:** after a library check, a notification ("Doppelte Hörbücher in der Bibliothek", ntfy, on by default) says when more books are there twice than last time; tapping it opens the "Doppelt" list.

### Changed
- New downloads: a file that is in the folder twice is taken once (the book used to be merged twice as long), with a note on the job. Tool leftovers (".tmp.m4b", ".part") are never taken as part of a book, also not by the library scan.
- Podcast seasons: a folder named "… Staffel 3" whose files are tagged with one episode ("S03E01 …") is looked up as the season, not as the episode.
- Candidates that hardly fit (under 20 %) and music albums that do not fit the files are no longer offered as choices.

## 1.2.7 – 2026-12-06

### Changed
- Corrections asked for in bulk ("Neu zuordnen" for several library books, "Alle neu erkennen") take a sure match right away instead of waiting under "Zu prüfen". When the sure match is the book that is filed already, nothing is touched at all ("Unverändert"). A single correction still waits for your pick.
- A re-filed library book keeps its folder: the old files step aside inside it and the folder is renamed when the new data asks for another place, instead of a new folder being made. Audiobookshelf recognises it as the same book (no new entry under "recently added"); when the path stays the same, Plex keeps it too.
- Covers: a book of the library keeps its own cover when it is corrected – also when the chosen match brings another one – unless the title changes to another book altogether. "Eigenes Cover behalten" beside the choices and in "Selbst eintragen" shows the current cover and lets you decide; it unticks itself when you type a completely different title.

### Added
- Matches from the German National Library get a cover from its cover service (by ISBN).
- The cover a book under review came with is shown on its card (`GET /api/audiobooks/{job_id}/cover`).

## 1.2.6 – 2026-12-06

### Added
- "Recognise all again" under "Zu prüfen": every book still waiting for a match is looked up again in the background with the current rules, one after another. Whatever is recognised for sure now is filed by itself; the others get fresh candidates. Duplicates and books that do not fit their request are left alone; a correction gets fresh candidates but always waits for a person. Admins only (`POST /api/audiobooks/rematch`).

## 1.2.5 – 2026-12-06

- **Podcast seasons are recognised:** Audible lists the seasons of its podcasts ("Wahre Verbrechen. Der
  Stern-Crime-Podcast: Staffel 4", "Deep Sleep: Staffel 2") as podcasts, and Hörwerk used to skip them, so only
  library records and other seasons were proposed. They are now candidates when files are recognised or details
  are filled in (with cover, narrator and title; they have no runtime of their own). The shop search for requests
  still leaves them out.
- **The right season or volume first:** "Staffel", "Season" and episode codes like "S03E01" now count as volume
  numbers, and a candidate without a series position is checked by the number in its own title. "Staffel 4" no
  longer gets "Staffel 11" to "14" as equal proposals; they are marked as another volume and sorted down, and
  *Fill in details* leaves them out.
- **Every word of the title counts:** a candidate must contain the words of the files' title too, in its title,
  subtitle or series. Audible names every Stenkelfeld album just "Stenkelfeld" (the subtitle tells "Zugabe" from
  "Die Dritte"), so far each of them fitted the title fully.
- **Twice the runtime:** when the files are exactly twice as long as the shop's book, the hint says the book is
  probably in the folder twice instead of only "runtime does not fit".
- "(Original Podcast)" and "(Audible Original)" are removed from titles before the lookup.

## 1.2.4 – 2026-12-06

- **Fill in details finds more and proposes less nonsense:**
  - A reader written into the author tag ("Charlotte Link gelesen von Franziska Bronnen", "… read by …") becomes
    the narrator, and the author is looked up without it. That is certain from the tag alone, so it is written
    without asking, also by the background round.
  - A book whose ASIN is no longer in the shop is looked up by title, author and length instead of stopping with
    "ASIN … not found".
  - A proposal must be by the same author and, where both lengths are known, roughly as long as the file: no more
    "Hitler" by Joachim C. Fest for another book, or a 12-hour season for a one-hour episode. If the best hit is
    implausible, the next plausible one is shown.
  - An album on Apple Music whose title, artist and length all fit counts as sure, like a CD from the German
    National Library.
  - German National Library: a main entry with another role (such as "Künstler") is no longer an extra author, and
    a name like "Gerda Strehlow, Gerda" no longer becomes "Gerda Gerda Strehlow". Narrators listed there are taken.
  - "(Abook)" is removed from titles like "(Ungekürzt)".
- **Chapter preview:** "… and 105 more" can be clicked to show all the changes.
- **Readable "after" chapter names:** in the dark and OLED themes the new names were light green on a light
  background; they now have a dark green background with enough contrast.

## 1.2.3 – 2026-12-06

- **Library books keep their right edition when matched again:** Audible.de names many books "Yoko (German
  Edition)". That suffix is now removed like "(Ungekürzt)" already was, so the shop edition is no longer scored
  far too low (67 % instead of 100 %). A record without runtime (such as one from the German National Library)
  can no longer reach 100 % against a book whose length is known: an unknown runtime counts half. On equal scores
  the candidate with a cover comes first. Together this lets *Tidy up → Match all* link far more books by itself,
  and *Match again* proposes the edition with cover, narrator and series instead of the bare library record.
- **Match several books again at once:** tick books in the library and choose *Match again* in the selection
  bar; they are recognised one after another and wait under *To review*.
- Library titles are compared without "(Ungekürzt)" and similar clutter when Hörwerk looks for their edition.

## 1.2.2 – 2026-12-06

- **No more empty start page:** *Discover → By genre* without a chosen genre used to show nothing but "pick a
  genre". It now lists the best sellers, best rated and new releases across the whole catalogue (with the same
  rules as *For you*), and *All genres* in the genre panel goes back to exactly that list.
- **Clearer health check behind a proxy:** while the reverse proxy is not in `TRUSTED_PROXIES`, the check no longer
  adds a second warning "the proxy reports no HTTPS". Hörwerk ignores the forwarded headers of an untrusted proxy
  by design, so the HTTPS line now says it will be checked once the proxy is trusted.

## 1.2.1 – 2026-12-06

- **Post-quantum for outgoing connections too:** Hörwerk's own connections (shops, indexers, Audiobookshelf, Plex,
  ntfy, the sign-in provider) now use rustls on aws-lc-rs and offer the hybrid key exchange X25519MLKEM768 first,
  with classic X25519 for servers that do not know it yet. One crypto library for everything: the ID-token check
  of the sign-in moved from ring to aws-lc-rs as well.
- **Licenses in the image:** every image builds its list of third-party licenses for exactly the libraries it
  contains (`/licenses/THIRD-PARTY-LICENSES.md`, on amd64 and arm64 alike), so it can no longer go stale, and
  FFmpeg's license text (LGPL 2.1) now ships with it as well (`/licenses/FFmpeg-COPYING.LGPLv2.1`). The CI checks
  that all three are there.
- **Updates:** ureq 3.6 (its update was stuck because an internal feature Hörwerk used is gone), rustls 0.23.48,
  http 1.6 and other small crate updates; the component table in `SECURITY.md` is current again (Rust 1.100,
  FFmpeg 9.1).

## 1.2.0 – 2026-12-06

- **Sign in through your own provider:** Authelia, Authentik, Keycloak, Pocket ID, Kanidm, Zitadel or any other
  OpenID Connect service can be the login (*Settings → Accounts*). Everyone connects their account once under
  *Account*, or Hörwerk creates accounts at the first sign-in; optionally only one group gets in, an admin group
  decides who is admin, and family accounts can be restricted to the provider while admins keep their password as an
  emergency way in. Built to the current rules: authorization code with PKCE S256, `state` bound to the browser,
  `nonce`, RFC 9207 `iss`, signed ID tokens only (RS/PS/ES/EdDSA), never matched by e-mail. A Hörwerk second factor
  is still asked for unless the provider reports one. Setup with examples in
  [docs/configuration.md](docs/configuration.md#sign-in-through-a-provider-openid-connect).
- **Security review (December 2026):** all dependencies checked against the current advisories (none open; Hörwerk
  uses no React/Next.js, so React2Shell does not apply). The CI no longer leaves a GitHub token in its checkouts and
  installs npm packages without running their install scripts, as the image build already did.
- **Third-party licenses:** `THIRD-PARTY-LICENSES.md` (also in the image under `/licenses`) lists the libraries of
  this build again – many had moved on since the list was last made.

## 1.1.0 – 2026-12-06

- **First steps:** after setup, a card on the start page shows what is done and what is open – folders, Audiobookshelf
  or Plex, the first audiobook, a second factor, and optionally indexers with SABnzbd and the family – each with a
  button to the page that does it. It goes by itself once the required steps are done.
- **Recycle bin with a period:** `_fertig` and `_ersetzt` no longer grow for ever. What Hörwerk puts there is emptied
  after a set number of days (30 for new installs; existing installs keep everything until a period is set). Size,
  period and *Empty now* are under Settings → Inbox & library.
- **The NAS's own recycle bin:** when the library sits on a share with a recycle bin (Synology `#recycle`, QNAP
  `@Recycle`, Unraid `.Recycle.Bin`, TrueNAS/Samba `.recycle`), put-away files go there instead of into a second bin,
  so nothing is kept twice (`BIN_USE_NAS=false` turns it off). Such system folders and `@eaDir` no longer show up as
  books.
- **Reconcile with Audiobookshelf both ways:** besides orphaned entries, the check now lists books that are in the
  library but that Audiobookshelf does not show (not scanned yet, no read access, an `.ignore` file), says so once
  when it reads another folder altogether, and can have Audiobookshelf scan right away.
- **Faster with big libraries:** the library list is several times faster (about 11 ms per page for 3000 books), and a
  library whose books all carry the same tags no longer makes the duplicate search take minutes and gigabytes.
- **Robustness:** every parser of outside data is tested with thousands of broken inputs; three crashes found that way
  are fixed (huge dates from an indexer, overlong file names from a template, a huge padding in a template). Moving a
  folder to another disk is atomic, and links in a download are copied as links.
- **Automatic · OLED** theme: light by day, true black at night.
- **Werkbank:** tapping an entry goes straight to that request or job – a series card unfolds at that volume and the
  entry lights up for a moment – instead of only to the top of the page.
- **Second factor:** *Open in the app* opens the authenticator app again.
- **Documentation:** a README written for people, a section on quantum computers in `SECURITY.md`, and the roadmap now
  says which further free sources were checked and why none of them allows what Hörwerk does.

## 1.0.19 – 2026-12-03

- **Library tidy-up, guided:** *Zuordnung* and *Angaben* check all their books in one round – sure matches are
  completed together, unsure ones are offered as a suggestion (with the book's own author, year and length next to
  it), the rest can be left as it is (*So belassen*). Every book on a tidy-up list says why it is there. Books can be
  settled by hand, an own cover settles a book, and a chosen edition settles it too. The tile numbers follow every
  change in the library.
- **Background matching with a settable score:** besides editions that are beyond doubt, the background round can take
  over suggestions from a match rate set in the settings (`LIBRARY_AUTOFIX_MIN`, `0` = never); the length always has to
  fit. A link is corrected only when the new edition is sure; books it could not settle are left alone for a while.
- **Duplicates tile:** books that are in the library more than once (same ASIN, same author and title, or same series
  and volume – another reading or another volume does not count); each copy names the others.
- **Audiobookshelf stays clean:** entries of books Hörwerk removed or replaced are removed from Audiobookshelf after its
  next scan – also after a restart in between. A missing entry goes when the same book lies without a fault in another
  folder, in Audiobookshelf itself or in the library. *Check orphaned entries* lists all of them; only entries are
  removed, never files, and nothing is removed while the library cannot be read.
- **Deleting an account** can take its requests along – all of them or only those of the last days – optionally with
  the audiobooks downloaded for them (a book somebody else asked for, or an upgrade of an existing book, stays). The
  dialog says beforehand how many requests and books it would take.
- **ISBN support:** ISBNs in tags, in the ASIN field or typed are recognised and looked up by number at the German
  National Library, Apple Books, Apple Music (CD barcode), MusicBrainz and Open Library; Amazon links with an ISBN work.
- **Requests:** who asked, when, and when the book was found; compact finished cards, a person filter, a *Neu* badge,
  the typical wait. Withdrawing a request deletes only files that were filed for it, unless an admin does it.
- **Indexers with a daily limit** can run in feed mode: one read of the newest releases a day, and open requests are
  searched on that copy; searches that had to wait are spread out.
- **Discover and search:** author lists reach newer books, a not-interested list per account, radio-play and abridged
  tags on cards, cleaner genre chips, no children's books as suggestions for a narrator; long result lists stay inside
  their frame.
- **Library safety:** a double that looks like another edition is never removed; selecting nearly the whole library
  cannot delete it, and more than ten books need a typed word.
- **Interface:** book details show folder, format, bitrate, size and file count for admins; statistics with a scale line
  and a sentence for the highlighted month; on the iPhone the page under a pop-up stays where it was; many smaller
  layout and wording fixes.
- **Setup and security:** the first setup always asks for the setup code from the container log, also from the home
  network. UI files are served from memory, compressed and revalidated.
- **Tags:** UTF-8 tags that were read as Latin-1 are repaired; shop titles and series names are tidied.
- **Documentation:** README in English and German with new screenshots and a demo; the other docs in English.
- Dependency updates (Rust 1.100.1, crates, GitHub Actions, cosign, Trivy, Playwright).

## 1.0.18 – 2026-11-20

- The contrast check runs against the real stylesheet (`tests/test_contrast.py`).
- **The library tidies itself first:** books without an Audible link are looked up in the background, and where the
  edition is beyond doubt (runtime within about 4 % and a fitting title, or title and author near identical) its ASIN
  and the missing year, narrators, publisher, series, description and cover are written into the M4B – the same as
  "Daten ergänzen", without anybody asking. A CD found at the national library or Apple Music counts as identified
  and no longer shows as "not linked". The tiles then show only what Hörwerk could not settle. It runs slowly after
  every library scan, looks at a book it could not settle again only when its files changed or after two weeks, and
  can be switched off (`LIBRARY_AUTOFIX=false`). The log names every book it completed.

## 1.0.17 – 2026-11-19

- **The library page, rebuilt around "what is there and what should I tidy up?":** search with Regal/Liste as two icons; one
  slim row of sort keys (Autor, Titel, Datum, ★ Audible rating, for admins also Zustand – the active key shows an arrow, a
  second tap turns it around); under "Zum Aufräumen" four tiles with a number each – *Kapitel*, *Angaben*, *Zuordnung* and
  *Schlecht bewertet* (Audible rating below 3.4 with at least 20 votes, which also puts the worst first) – a tap shows only
  those books; the selection bar sticks to the top while scrolling (Kapitel, Ergänzen, Löschen, Alle); everything else of a
  book is in its "⋯" menu. The condition numbers on the covers are gone. Check and Audible data run by themselves in the
  background (after every library scan, only what is missing); one ↻ looks at everything again.
- **Admins only:** the order by condition, the tidy-up filter and the scores are ignored and not sent for other accounts;
  deleting was and is admin-only.
- **Discover:** another list (tab, genre, length or year) no longer leaves the previous list's book in the column on the
  right – on wide screens it starts with the first book of the new list.
- **Chapter names that are numbers already stay:** `Kapitel 36` is no longer renumbered by its position (`Kapitel 16`)
  when other names are mixed in.
- **Rating order you can read:** the library sorts by the rating exactly as shown (3,1 · 3,5 · 3,7 …); ratings with fewer
  than 5 votes follow the others, books without a rating are last.
- **Select all and delete the selection:** the bar over the library has "Alle (N)" – every book that matches the search
  and the filter, not only the ones loaded – and "Löschen" for the ticked books (one question, one call).
- **A file without sound does not stop a book:** an empty stub (shorter than two seconds, no audio) among the files of a
  split download – e.g. an empty "Opening Credits" – is left out and noted in the log instead of ending the job with
  "Keine Tonspur".

## 1.0.16 – 2026-11-19

- **Library controls much shorter:** one slim row of sort keys (Autor, Titel, Datum, Zustand, ★ Audible rating) – the
  active key shows an arrow, a second tap turns it around (↑ ascending: A→Z, oldest, lowest condition or rating first);
  Regal/Liste are two icons beside the search; the findings are short chips with a count in one scrolling row, and the
  two check buttons ("Prüfen", "Audible-Daten") share one line with a one-line summary.
- **Chapter preview for the phone:** every changed chapter shows what it was (red, struck through) above what it will be
  (green); no explanations, no left/right columns.
- **Dune-style names:** a counter that the book title hid (`… - 01 - Dune II 01`) is found afterwards, so such chapters
  become `Kapitel 1`, `Kapitel 2` … instead of `01 - Dune II 01`.
- **Own cover:** the "Cover" button of a library book uploads a picture (JPEG/PNG) for books nobody offers a cover for;
  it becomes `cover.jpg`/`cover.png` in the folder and the picture inside the M4B, the other tags stay.
- **Complete details for the selection:** "Daten ergänzen …" in the selection bar shows, per book, what Hörwerk can add
  where it is sure about the edition (its ASIN, or a close match of title, author and length) – year, narrators,
  publisher, series, description, cover – and adds it with one click for all. Only gaps are filled.
- **Books stay where they are:** rewriting tags, chapters or the cover never moves or renames a book; the temporary
  file is hidden while it is written, and "Neueste" keeps the date a book was first seen, so an updated book does not
  jump to the top.

## 1.0.15 – 2026-11-18

- **Library check:** a button (and the first time a library is seen, automatically) looks at every book locally and
  gives it a condition score with findings – chapter names that repeat the title or say nothing, no chapters, cover,
  year or narrator missing, no Audible link, not an M4B. Findings are filters, the library can be sorted by condition
  (worst first), and the fixes are the existing buttons. It runs in the background and changes nothing by itself.
- **Audible data, sort by rating, wrong editions:** "Audible-Daten laden" fetches rating and runtime of the library's
  books (by ASIN, slowly in the background, kept for a month). The library can then be sorted by Audible rating, worst
  or best first – votes count, so 4.9 from two people does not beat 4.6 from two thousand – and each row shows the
  rating. A file whose length is far from Audible's (8 % and 5 minutes) gets the finding "Laufzeit weicht stark von
  Audible ab (andere Fassung?)".
- **Real chapter names before numbering:** when renaming chapters would only leave "Kapitel 7", Hörwerk first looks
  for real names online – Audible's chapters (same length ±2 %, same number of chapters, names that say something) or
  the track names of the CD at Apple Music (same number of tracks, every chapter starts where the track before it
  ends, total length ±3 %). Only then it numbers. The preview says where a name comes from.

## 1.0.14 – 2026-11-18

- **Works that exist only as a CD:** when Audible finds nothing or only weak matches, Hörwerk also asks the German
  National Library (audio media only) and Apple Music (albums, with cover and the summed track lengths). Their matches
  carry a runtime, are ranked together with Audible's, and a national-library match is taken over automatically only
  when title, author and runtime fit very closely.
  The job log says how many matches came from there. `METADATA_FALLBACK=false` switches it off.

## 1.0.13 – 2026-11-17

- **Second factor:** replacing or switching off an existing second factor needs the password and a current code; a
  stolen session alone is no longer enough. The account page has "Set up a new key" for it, and database errors while
  saving are reported instead of ignored.
- **Downloads connect only to checked addresses:** covers and other outside downloads are resolved once; the connection
  uses exactly the public addresses that passed the check, for every redirect hop (no DNS swap in between).
- **Slow requests:** a JSON request body must arrive within 20 seconds.
- **Bounded helper output:** ffmpeg/ffprobe output kept in memory is capped (stderr: its tail), and still drained.
- **Covers:** background fetching uses one bounded worker pool instead of new threads per list; a waiting request now
  finds the finished file.
- **Accounts:** the "last admin" rule is checked in the same lock and transaction as the change, so two admins can no
  longer remove each other. Password hashing runs outside the database lock, in blocking workers, at most four at once.
- **Chapter names:** a counter stuck to the book title (`Der Federmann002`, `Der Federmann003` …) is recognised as a
  counter, so these chapters become `Kapitel 2`, `Kapitel 3` … instead of staying as they are.
- **Rename chapters again, with a preview:** tick library books (M4B) – or use the "Kapitel" button of one – and see
  every chapter as "now → new" with the reason; only "Apply renaming" writes the M4B, "Cancel" changes nothing.
- **Decisions in the log:** every chapter cleaning writes one line (how many names changed and why: book title or
  author removed, repeated text, counter, numbered …); the debug level adds one line per chapter.
- **Upload:** Cancel and Escape work in every phase (also while the session is being created) and clean up.
- **Settings:** when the saved values cannot be loaded, the form stays locked and offers "Reload" instead of letting
  empty defaults be saved.

## 1.0.12 – 2026-11-16

- **First setup behind a proxy:** the setup code is only skipped for visitors from the own network who also use the own
  network's address (an IP, `localhost`, a name without a dot, `.local`/`.lan`). Under a public name it is always
  required – even when a proxy in the home network hides the visitor's address and sends no forwarding headers.
- **Login only succeeds when the session is stored:** a database error while saving the session no longer hands out a
  cookie for a login that would not hold; the page says so and the log has the cause.
- **A two-factor code cannot be used again after a restart:** the last accepted time step is stored per account.
- **Prometheus metrics:** `GET /api/metrics` (set `METRICS_TOKEN`; only with `Authorization: Bearer <token>`): queues,
  jobs by status, requests, library, uptime and held locks – counts only.
- **Indexers from Prowlarr** (Settings → Downloads → "Take indexers from Prowlarr"): address and API key of Prowlarr; its
  Usenet indexers are added as indexers of their own (asked through Prowlarr), known ones stay, torrents and switched-off
  ones are skipped, nothing is deleted.
- **Settings export/import** (Settings → General → "Moving to a new server"): settings and sources (indexers, SABnzbd) as
  a JSON file, API keys only with "Export with keys"; the file can be loaded on another server. Accounts, requests and
  the library are not part of it.
- **Phone flows in real WebKit:** the CI runs the new iPhone tests (login, tab bar, NZB picker) in WebKit as well.
- **arm64 image:** the release now builds the image for amd64 and arm64 (each on its own native runner) and publishes one multi-arch
  tag; signature, SBOM and build provenance are bound to its digest. A CI job checks the arm64 image on every change.
- Unused leftovers of the Rust port are removed (the crate-wide `allow(dead_code)` is gone).
- **iPhone: the end of a long list is reachable:** the body had a fixed height on phones, so long pages overflowed it and Safari
  left out the room for the work bar and tab bar – the last entry (e.g. its "Anfragen" button) sat under them. The body is
  now as tall as its content. A new test (run in WebKit in CI) checks the last entry sits above both bars.
- Docs: the security notes point to the tests that really exist; an outdated comment in `main.rs` is corrected.

## 1.0.11 – 2026-11-16

- **NZB files can be picked on the iPhone:** the file picker no longer filters by type (iOS does not know ".nzb" and
  greyed such files out); the name and the content are checked on upload instead.
- **Clearer buttons for a book that is in the library twice:** "Neues nicht übernehmen" (removes the second copy) and
  "Vorhandenes ersetzen"; the box says where the second copy lies and that the new M4B was made from it, the versions
  read "Vorhanden" and "Neu aus dem Doppel". For downloads "Altes ersetzen" is now "Vorhandenes ersetzen".

## 1.0.10 – 2026-11-16

- **Upload an NZB file for a request:** "NZB-Datei hochladen …" in the request's Releases window (also from the phone's
  downloads). The file goes to SABnzbd (as SABnzbd's own "Add NZB" does), and the request follows the download like a
  release it picked: "Lädt", the history notes who uploaded it, and the download is matched to the request when it
  arrives. Only who may search for requests can upload; files that are not NZBs are refused.
- **A library book that is there twice no longer comes back:** "Alte Fassung entfernen" (formerly "Verwerfen") on a
  conflict from the gentle conversion removes the old copy from the library – moved to `_ersetzt` or deleted, as set
  under "Alte Dateien danach" – and from the index. Before, only the new M4B was thrown away; the old MP3s stayed "not an
  M4B" and were converted again after every start. Nothing is removed when the kept book lies inside that folder.

## 1.0.9 – 2026-11-16

- **A hanging part no longer stalls the whole app:** the audiobook list and the live updates are worked out off the web
  server's threads. If they wait too long, the page says so (with a hint to the log) instead of every page getting slow.
- **Lock watchdog:** when a lock stays held for more than 30 seconds (a job, the job list, the inbox, the queues, the
  library index, the database or the log), the log says which one – so a hang can be found and fixed.
- **Debug log:** "Debug aufzeichnen" on the Protokoll page (setting `log_debug`, stays on until switched off) also
  records every request with its duration, every processing step and queue step, every outside fetch (without query
  strings or keys), live connections, library scans and locks held for more than 10 s. "Alles mit Debug" shows them.
  Slow answers (3 s and more), slow saving and a slow audiobook list are logged as warnings even without debug.
- Every log line shows its level in front – `DEBUG`, `INFO`, `WARN`, `ERROR` – as log files write it.
- **"Als „…“ ablegen" works for books read from their tags:** the own title was lost when the details were read from the
  tags again, so the book came back with the same conflict instead of being filed. Picking another match or entering
  details drops the own title again.
- The own title no longer repeats the authors when the tags name only one of the folder's "A & B".

## 1.0.8 – 2026-11-15

- **The log survives restarts and updates:** it is also written to `config/logs/hoerwerk.log` (rotated at 5 MB) and the newest
  entries are back after a start.
- **A metadata.json beside the files is checked before it is trusted** (e.g. the one Audiobookshelf writes): if the folder names
  another author, a short title leaves out a word of the folder name, or the shop's runtime of its ASIN does not fit, Hörwerk
  searches itself instead of filing the book under the wrong title.
- Translators, editors and illustrators in a metadata.json ("Name - Übersetzer", "Name (Hrsg.)") are no longer taken as authors;
  with only a translator listed, the author comes from the folder name.
- A match or details picked under "Zu prüfen" are no longer replaced by the metadata.json of the folder.
- Folder names with two authors ("A & B - Titel") are recognised.
- A short title that leaves out a word of the folder name ("Stenkelfeld" for "… - Stenkelfeld - Zugabe") is no longer filed
  without a look – it may be another work of a series or brand.
- **"Schon in der Bibliothek" shows which book it is:** cover, authors, narrators, path, the folder it was filed from (for books
  filed from now on) and a button to view it. When only author and title are the same but the folder name says more or the
  runtime differs a lot, the box says it is probably another work and suggests filing it under its own title
  ("Stenkelfeld – Zugabe"). Conflicts noted by older versions are checked again after the update.

## 1.0.7 – 2026-11-15

- **Large libraries start fast:** the library index now keeps every book's full details in the database, so a restart no longer reads
  all audio files again (5000 books: about 4 minutes before, 2 seconds now). After the update the library is read once more.
- Checking search results and requests against the library is faster with thousands of books (match keys are cached per book).
- "Nicht als M4B" shows 200 books at a time with "Mehr anzeigen" instead of rendering the whole library at once.

## 1.0.6 – 2026-11-15

- **Failed downloads are noticed:** a download still being checked, repaired or unpacked in SABnzbd no longer counts as finished; when it
  fails there (e.g. too many missing blocks), the request blocks the release and tries the next one – also requests already waiting.
- **A cancelled import no longer leaves its request hanging** on "Wird verarbeitet": the release is blocked and the request searches on.
- A release that goes to review after an earlier one failed is noted on its request again; SABnzbd's history is read further back
  (60 entries) so busy days don't hide a finished or failed download.
- **A program error no longer stops Hörwerk:** it ends only the request (which answers with an error number) or the one thread; every such
  error is written to the *Protokoll* ("Programmfehler in … – bitte melden") with where it happened.
- **A very long search term no longer crashes the server:** some text rules gave up on pathological input with a panic, which ended the
  whole process; they now leave such text unchanged, and search terms are cut to 300 characters.
- A broken or shortened invitation link says that the invitation does not hold (instead of raw JSON); unknown addresses lead to the start.
- *Indexer & SABnzbd* on the phone: each indexer is laid out in readable rows (name and categories, address, key, then *Aktiv*, *Zuerst*,
  move up and remove) instead of a cramped row that ran off the screen.
- **Library on the phone:** scrolling no longer jumps back to the top while something is being converted (live updates no longer rebuild
  the list).

## 1.0.5 – 2026-11-15

- **No more endless "Download fertig – wartet auf den Eingang":** a request whose finished download never shows up as an import is marked
  available when the book is in the library (a pack, an import whose entry was removed), otherwise after 6 hours the next release is tried.
- **Hörwerk knows the other recordings of a requested book:** other narrators and years of the same title by the same author, from Audible
  and BookBeat. The *Releases* window lists them (the one asked for first), and a release that names the narrator or the year of another
  recording is not loaded – one naming the requested narrator ranks higher.
- **A download that does not fit a request asks what to do** (wrong length, another recording's length, another book) instead of deciding
  alone: *Verwerfen* deletes it and blocks the release for this book, *Behalten* files it as the book it is; either way the request searches on.
- **Picking another book than requested asks first:** on a download for a request, choosing a match that is not the requested book offers
  *Löschen und weitersuchen* (the default) or, on purpose, *Trotzdem ablegen*.

## 1.0.4 – 2026-11-15

- **Nothing is converted on a guess:** when Hörwerk is not sure which book a download is, it waits under *Zu prüfen* first and converts only after
  a match was chosen.
- **A wrong download for a request is deleted:** when the content turns out to be another book, the import stops, the download is deleted, the
  release is blocked and the request searches on. On a job from a request, *Falsches Release* does the same by hand.
- **Short titles are not grabbed on a guess:** a release that names more than author and title ("Odyssee op Koelsch", "Odyssee – Ein Weltgedicht")
  is no longer downloaded automatically; the request says so and the release can still be chosen under *Releases*.
- **Cancel means cancel:** *Abbrechen* during recognising no longer lets the job carry on into converting.
- **Delete requests at any time:** a running download is stopped in SABnzbd (its files deleted), a running import cancelled and its download
  deleted; for a book that arrived, Hörwerk asks whether it should leave the library too. Family accounts delete their own requests, admins all.
- **Delete from the library (admins):** in the details of a library book – moved to `_ersetzt` or deleted, as set for replaced originals.
- *Fertige ausblenden* only hides the finished jobs (a second click shows them again) instead of deleting them from the list for good.
- **Werkbank:** the sidebar shows what is being worked on – downloading, unpacking, recognising, converting, tagging – with a progress bar.
  On the phone a slim bar above the tab bar, only while something is running. Admins see every job, family accounts their own requests.
- **Statistik counts every listener:** Audiobookshelf accounts and Plex profiles without a Hörwerk account get a card too (asked for nothing,
  heard X), and their hours count in the listening chart and the genres. Whoever neither asked for nor heard anything in the period has no card. The genre ribbon now shows what was heard when that is known.
- **Merge listeners:** under *Statistik → Hörer zusammenführen* an admin joins an Audiobookshelf account and a Plex profile of the same person
  into one card (and splits them again).

## 1.0.3 – 2026-11-14

- **Entdecken: filters instead of a wall of chips.** One row with *Genre*, *Länge* and *Erschienen*. The genres fold out on demand: main
  category, then its subcategories; a second tap on what is picked, *Alle Genres* or the × takes it back. On *Für dich* and *Aus der Kritik*
  the filters narrow the list; on *Nach Genre* the genre chooses the list and it asks for one when none is picked.
- The genre *LGBT* is no longer offered for picking (its books still show up in their other genres).

## 1.0.2 – 2026-11-14

- **Critics' picks are matched again** when the review address names a newer edition – picks already stored with an older recording are corrected once.
- **UK and US titles match:** "Philosopher's Stone" and "Sorcerer's Stone" count as one title, and the search asks for both.
- **Series with signs in the name** (*Die drei ???*, *Die drei !!!*): the search asks for "Fragezeichen"/"Ausrufezeichen" and the episode
  number; an episode release that names series, title and number is accepted without the author (H.G. Francis is never in it).
- **Daily indexer limits** rest only until the next possible reset (local midnight or midnight UTC, whichever comes first) instead of a full day.
- **Mac/iPad:** the sidebar and the detail column stay in place while the page scrolls.
- **Detail column** closes when you go to another page (it stayed open from *Entdecken* on *Suchen*); a list that arrives after you left no longer opens it.
- **After an update** an open tab says "Hörwerk wurde aktualisiert" and offers to reload, instead of running the old version until reloaded by hand.
- Critics' picks no longer show "via review".
- **Phone:** the detail sheet keeps the book's colour all the way down when scrolling (it ended halfway as a box).
- **Broken characters in release names** ("Philosopherâ€™s") are repaired before matching.
- **Protokoll tells more:** a search without a fitting release logs which releases were turned down and why, which indexers failed or rest; the details of a book log what the shop answered. If the description cannot be loaded, the column says so.

## 1.0.1 – 2026-11-14

- **Details for every suggestion:** tips from critics now open with description and *Similar to* as well.
- **Covers load in parallel:** the server fetches the covers of a list at once instead of one by one.
- **Smaller covers:** lists load Amazon covers at 300 px, the detail column at 600 px, instead of the original size.
- **Cover colours** follow the dominant colour of the cover instead of an average that turned most books brown.
- **Critics' picks:** a review of a new edition (year in the review address) is matched to a recording from that year, not to an older one with the same title.
- *Hörbücher → Nicht als M4B:* unticking *Alle* clears the selection again; the file-renaming tick says that it only concerns the old files.

## 1.0.0 – 2026-11-14

The first release. Hörwerk turns folders of MP3s, CD rips and downloads into one clean, tagged M4B per book – and lets the family
request, follow and discover audiobooks. Earlier numbers (7.x) were development versions; their history is below.

- **A new look – “Werkstatt & Regal”:** warm papers instead of neutral grey, covers on shelves, progress as a waveform.
- **Three colour schemes:** Hell (Papier), Dunkel (Abend – warm espresso instead of grey) and OLED (Nacht – true black). Choose under
  *Konto → Anzeige*: for all your devices (saved in the account) or only for this device. "Automatisch" follows the device.
- **Navigation:** a sidebar on iPad and Mac, a tab bar on the iPhone (*Entdecken · Suchen · Anfragen · Hörbücher · Mehr*). *Mehr* holds
  Protokoll, Statistik, Einstellungen and the account, with a red note when something failed lately.
- **Entdecken:** one column with the tabs *Für dich · Nach Genre · Aus der Kritik · Gefolgt* and genres as chips. Several authors or narrators
  stand as running text ("… u. a.").
- **Hörbücher:** the library as a shelf (covers stand on a board) or as a list; *Besser*, *Kapitel* and *Korrigieren* are icon buttons.
- **Protokoll:** choose the period – 15 min, 60 min (default), 24 h or everything.
- **Progress as a waveform** – downloads, conversions and requests; the sign-in page carries the same track as a signature.
- **Search starts with the shops:** *Suchen* only matches Audible and BookBeat. *Anfragen* then asks the indexers in the order set under
  *Einstellungen* and stops at the first very good release. Searching indexers and LibriVox directly is a link shown only when nothing was found.
- **Details everywhere:** picking a book shows cover, date, length, narrator and description; library books open the same column.
- **Statistik on the phone** has the genre ribbon and the listening hours per month.
- **Details of an audiobook:** on wide screens (Mac, iPad landscape) a column on the right, otherwise a sheet from below – cover, description,
  facts, request and search, and *Weiterstöbern*: more by the author or narrator, the whole series, and **Ähnlich wie** (what listeners of the book also
  listened to, from Audible). A tap on a similar audiobook opens it right there; *Zurück* leads back. In *Entdecken* and *Suchen*.
- **The colour of a book:** cards, requests and the detail column take a tone from the cover – read from the picture, a cloth tone; without a cover
  from the tone of the stand-in tile. Online covers go through a cache on the server (`/api/cover`, public https hosts only), so the browser no longer
  asks the shops' image servers.
- **iPhone app:** Hörwerk can be put on the home screen and then runs full screen ([guide](docs/iphone-app.md)); manifest and icons are
  served without signing in, nothing else is.
- **License:** [PolyForm Noncommercial 1.0.0](LICENSE) – free for personal and other noncommercial use. The licenses of all Rust libraries are in
  `THIRD-PARTY-LICENSES.md` and in the image under `/licenses`.
- Wording: "Hörbuch/Hörbücher" instead of "Buch/Bücher" throughout.

## Development history (versions before 1.0)

## 7.20.0 – 2026-11-13

- **New license:** Hörwerk is now under the [PolyForm Noncommercial License 1.0.0](LICENSE) – free for personal and
  other noncommercial use. Earlier versions (7.19.0 and older) were published under the MIT license; their releases
  and images were withdrawn.
- The licenses of all Rust libraries are in `THIRD-PARTY-LICENSES.md` and in the image under `/licenses`.
- The README was rewritten (new introduction, no comparison with other projects).

## 7.19.0 – 2026-11-13

- **Follow authors and narrators:** tap a name on any card to see all their books at Audible, tick some or "all
  missing" and request them as one request (it counts once for the monthly limit). Following someone means a new
  book is requested by itself once a day – or only marked as new under *Discover → Following*, which lists everybody
  you follow.

## 7.18.0 – 2026-11-12

- **Convert the library bit by bit:** under *Audiobooks → Not an M4B*, "Convert all, bit by bit" turns the MP3 books
  into M4Bs one after the other, with one CPU core at the lowest priority. New books and downloads go first; what is
  unclear waits under "To review"; it stops by itself when nothing is left.
- **Sort with one tap:** releases by best, newest, oldest, largest, smallest, name or indexer; the library by author,
  title, newest, oldest or "not M4B first".
- **Phone:** tapping into a field no longer zooms the page; the log shows time and source in one line and the text
  below it; the release window uses the whole screen and gives every verdict its own line.
- **Tidier pages:** *Search* no longer shows the sources box – connections live under *Settings*, the search only
  says when an indexer or SABnzbd is missing. *Audiobooks* has no sidebar any more: upload and "Check inbox" sit next
  to the heading, the inbox status is one line that only grows when something needs a look. Library scan (now with
  its interval and "Scan now") and the one-off `desc.txt`/`reader.txt` cleanup moved to *Settings → Inbox & library*.
- **"How it works" boxes can be switched off** for everybody under *Settings → General*.
- **Blocked addresses in the UI:** *Settings → Accounts → Security* lists the addresses Hörwerk blocked after failed
  logins, with **Unblock**; the health check links there.
- **Sandbox hint explained:** when ffmpeg runs without Landlock, the health check says why (kernel without Landlock,
  not switched on at boot, or forbidden by Docker) and, behind a **?**, how to switch it on – including Unraid.
- Fixed: "Tidy chapters" changed the M4B, but Audiobookshelf kept showing the old names – it reads them from
  `metadata.json`, which is updated now as well (also for books tidied before), followed by a rescan.

## 7.17.2 – 2026-11-12

- Fixed: the server could freeze for good when a new folder arrived in the inbox at the very moment another book
  started its next step (two parts waiting for each other). Found while filing eight books at once; there is a test
  for exactly that now.
- The README is a short overview with a demo; the manual moved to `docs/` and `docs/de/`.
- English UI: the button says "Request" (not "Requests"), and quotation marks follow the language.

## 7.17.1 – 2026-11-12

- Every version is now a Git tag, a GitHub release and its own image tag, so you can pin a version instead of
  `latest` and go back to an older one.
- *Settings → Health* shows the commit the image was built from next to the version.
- New test: a crash in the middle of filing (old copy put aside, new one not there yet – or there, but the old one
  not archived yet) loses nothing and files nothing twice.
- Security page: brought up to the current version; a test keeps it from going stale.

## 7.17.0 – 2026-11-12

- Clean chapter names: track numbers, the book title and text every track repeats go ("01 - Book (Full-Cast
  Edition): Chapter One - The Worst Birthday" → "Chapter 1: The Worst Birthday"), number words become digits,
  nonsense falls back to "Chapter N" / "Kapitel N".
- Track numbers in the tags that contradict the order of the file names: the book waits for a look.
- **Tidy chapters** for books that are already in the library.

## 7.16.0 – 2026-11-12

- The right edition: a release that clearly is another recording (other narrator, reading instead of full cast,
  older than a new production) is not loaded.
- Downloads are checked by runtime, narrator tag and chapters before they are filed.
- Every library book can be **corrected**, marked as the **wrong edition**, or searched again for a **better
  release** that then replaces it (the old file is archived).

## 7.15.0 – 2026-11-10

- Requests show download progress, time left and speed, then the conversion step.
- Another edition of a book no longer counts as "already in the library".
- An indexer's daily search limit is no error: it rests until midnight, and searches use fewer API calls.

## 7.14.0 – 2026-11-08

- The server is a single Rust program (smaller image, faster, no interpreter); same database as before.
- Free audiobooks from LibriVox in the search (German and English).
- Preferred indexer: asked first, the others only when it has nothing that fits.
