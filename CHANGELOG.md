# Changelog

What changed in each Lake release, newest first. Add a line under **Unreleased**
with every change people will notice; the Cut release workflow moves those lines
under the new version. Lake shows them in Settings > Updates as "What's new", so
write for the person using Lake: one plain sentence per line, starting with "- ".

## Unreleased

- "Show files" on a clip from your Droplet now shows every file of it. Beside the stereo recording (`source.flac`) the memory's folder holds `original.drp`, the sound of both microphones exactly as the Droplet stored it. Lake moves it there from the `droplet` folder when the clip is imported, so it is stored once. Clips imported before this keep theirs in the `droplet` folder.

- A clip recorded on a Droplet that lost power before it reached your computer (a flat battery, or a Droplet that runs from a cable) no longer lands under the last date the Droplet knew, which could be days ago. Lake now dates it just before the Droplet was plugged in, and still marks the time as estimated.

- In a protected library, a hook, plugin or script of yours that runs `lake` itself is no longer asked for the passphrase: it works as it does in a plain library, for as long as Lake has the library open.

- New for a protected library: Settings > Library can change the passphrase and show the 24 recovery words again, after you type the passphrase or the words (or use Touch ID where it is on). In a terminal, `lake passphrase` and `lake passphrase --words` do the same.

- If protecting a library is cut off halfway (Lake quit, the computer slept or lost power), Lake now finishes it by itself: the next time it starts it asks for the passphrase, locks the files that were left, and opens the library. Before, it sent you to a terminal.

- When clips come in from your Droplet, a bar across the top says how many and which day of the Timeline they are under, since a clip is filed under the day it was recorded, and Show opens the newest one. Before, a sync that ran by itself said nothing outside the Droplet tab.

## 0.5.1 (2026-12-26)

- Every field that asks for or sets a library's passphrase has an eye button that shows what you are typing, which helps most with the 24 recovery words. The fields are now marked the way a sign-in form is, so a password manager that fills other apps (1Password's Universal Autofill, right-click > AutoFill > Passwords on macOS 14 or newer, an auto-type tool) knows where the passphrase goes.

- "Protect this library with a passphrase" in Settings can be switched off again: Lake restarts, asks for your passphrase (your 24 recovery words or Touch ID work too) and removes the encryption from every file. No terminal is needed any more, and the text under the switch says in plain words what it does. If that is ever cut off, Lake finishes it the next time it starts.

- Hooks, plugins and your own scripts now run in a protected library too, whenever it is unlocked, and do there what they do in a plain one. Lake hands them a readable copy of the memory's files in a private folder for as long as they run, keeps what they wrote, locked, and removes the copy.

## 0.5.0 (2026-12-25)

- The rest of the app's action buttons have icons too (Send, Done, Save, Sync, Rebuild index, Forget, Set up, Check now and more), and three buttons that were larger than their neighbours (Try again on a failed memory, Export all now, the key page link in a connection's setup) are now the same size as them.

- New on a Mac with Touch ID: your fingerprint can open a protected library in place of the passphrase. Lake offers it when you protect a library, or the next time you type the passphrase, and "Open with Touch ID" in Settings turns it on or off.

- New, and off unless you turn it on: "Protect this library with a passphrase" in Settings (or `lake protect` in a terminal) locks a library with a key of its own, so that its recordings, transcripts and notes are files nobody can read without your passphrase or the 24 recovery words it shows you once. `lake unprotect` in a terminal makes the library a plain one again, every file as it was. The Lake app asks for the passphrase when it starts on a protected library and opens it like any other, playing its recordings without writing a readable copy to the disk, and what you record there is locked as the sound comes in. A protected library runs no hooks or plugins, and `lake` asks for the passphrase each time.

- Settings is split into pages (General, Library, Labels, Speakers, Models, Export, Connections) picked from a list on the left, and has a search box that finds a setting by any word on it. Every setting is still there.

- More buttons carry an icon beside their name: a plus on New rule, a folder on Show folder and Show files, a bin on Delete, and others for trying, editing, undoing and downloading.

## 0.4.2 (2026-12-25)

- A long message at the top right, such as the one for a file Lake cannot read, no longer stretches the app wider than its window.

- The model that sorts memories and searches them by meaning is a 392 MB download instead of 573 MB, and sorts and finds as before. If you already have it, nothing changes and nothing is downloaded again.

- On Linux, Lake plays a recording straight from disk using a local loopback server to workaround the unsupported `asset://` URl scheme in Tauri. It replaces the workaround that used to load entire audio files into memory.

- Stopping a recording no longer puts a "Recording saved" bar across the top of the window: the status at the top right already shows Lake working on it.

- Deleting several memories at once no longer ends with a "memory … not found" message.

- Lake now sorts memories into three labels: Memory, Conversation and Reminder. Research and Notes to self are gone; a memory Lake had called Research becomes a Memory, or whatever else it is. You can make either again as a label of your own.

- A new library starts with two rules: saying "remind me" labels a memory Reminder, and a Reminder shows in Needs you. The "Reading list" and "Note to self" rules no longer come with Lake. A rule of your own that names Research or Notes to self stops running and is marked on the Rules page until you change it or make that label.

## 0.4.1 (2026-12-24)

- Lake can write a memory's title itself: a few words on what was said around the button press, in place of the clip's first sentence. Download "TinySummary 1.0 (0.7B)" in Settings (494 MB, English only); it runs on your computer, and titles the memories made after that.

- Recordings play on Linux. The player said "The audio file is not available" for every memory.

## 0.4.0 (2026-12-23)

- A clip from your Droplet now shows where you pressed the button: a flag on the waveform, a mark in the transcript you can click to play from, and a line that says how much was kept from before the press and how long it went on recording. The note of the memory says it too.

- Your library folder is private to your account on a Mac or on Linux. Lake sets this each time it opens the library.

- Building a rule: what a step does is picked from a list that says what each action is for, not from a menu. What Claude or ChatGPT writes is called "Claude response" or "ChatGPT response", and when a rule asks more than once, Change the title and Add to the memory let you pick which response they use.

- In the "What should this step do?" pop-up, the title and Close stay in place while the list of actions scrolls.

- An answer on a memory's Added tab shows a table as a table, and a link inside bold text as its words and address.

- Lake tells you when a library was made by a newer Lake than the one you are running, and leaves it untouched until you update, instead of opening it.

- Checking a key in Settings > Connections no longer waits for ever: the check, and every step that asks Claude or ChatGPT from the app, now reaches the service.

- Editing a connection no longer asks for its key again: the key in the keychain shows as saved, and you can go straight on to the limits. The button on the Connections page is called "Edit…". The daily limits step says where a web search is turned on: in the rule, on its Ask step.

- Forgetting a person in Settings > Speakers now also removes their voice print from every memory they speak in, deleted ones included. A name you typed into a memory stays.

- Deleting a memory now removes every copy: the copies a Droplet sync left in your library and the player's copy go at once, and the memory itself leaves the trash for good 30 days later. Settings > Maintenance shows what is in the trash and has "Empty now" (`lake trash`, `lake trash empty`). Memories already in the trash get 30 days from the first time this version runs.

- Two new rule steps keep what Claude or ChatGPT wrote: "Change the title" names the memory after the report (a title you typed yourself is never replaced), and "Add to the memory" puts the report on the memory, on an Added tab beside what was said. Undo takes both back.

- A memory that Claude or ChatGPT added to says so: its row in the lists carries a small Claude or OpenAI logo at the foot of its coloured ribbon, and the memory has a tab for each, "Added by Claude" and "Added by ChatGPT". Additions made before this update stay under "Added".

- Ask ChatGPT: a rule step can ask OpenAI's models the way Ask Claude asks Claude, with your own OpenAI API key (Settings > Connections, or `lake connect openai`). It is off until you set it up and sends only what Ask Claude would send.

- While Claude or ChatGPT is still writing, "What rules did" says "Claude is working on it…" instead of a yellow "Could not: runs in the background". A step waiting for your yes, or one you said no to, no longer looks failed there either.

- Writing a prompt for Ask Claude has room now: "Open the editor" gives a large box with bold, italic, heading and list buttons, buttons that drop in what was said, the title or an earlier step's result, and your saved prompts beside it to load, rename, save over or remove.

- Try it: a saved rule can be tried on any memory from the rule builder (`lake rules try <memory> <rule>`). It shows what each step would make and what a step would send, uses the report from the last real run instead of asking Claude again, and sends and changes nothing.

- My prompts: save a prompt you wrote for Ask Claude under a name and start another rule from it. Each is a file in your library's `prompts` folder (`lake prompts`), and a rule keeps its own copy, so changing a saved prompt changes no rule.

- The rule builder can make rules with Ask Claude: steps are numbered, each shows what it makes, and a later step takes the report above it without you naming anything.

- Ask Claude: a rule can hand a memory to Claude with a prompt you write and keep the answer as a report (`anthropic.ask`), with a web search if you turn it on. Set it up with your own Anthropic key in Settings > Connections or `lake connect anthropic`. Nothing is sent until you do, and Lake's privacy wording now says so: nothing leaves your computer unless you connect a service.

- Lake can keep connections to outside services, each with your own key in the system keychain (Settings > Connections, `lake connect`). A connection can only reach the service it names, has a daily limit, and every call is on the record. Claude and ChatGPT are the two so far.

- A rule's step that sends something out can ask first (`ask_first = true`): it waits in Needs you showing the exact values, with Send, Edit, Don't send and "Don't ask again for this step" (`lake rules approve`, `lake rules reject`). Rule runs lists the values each step sent.

- A rule's steps can hand results to each other: a step names what it makes with `into` and the steps below use it as `{{ name }}`. Each result is a file in the memory's folder that you can read and change, a failed step shows in Needs you and can be retried from where it stopped (`lake rules retry`), and a run that Lake's quitting cut short goes on at the right step.

- After a model has downloaded, Lake says what it is doing instead of standing at "488 MB of 488 MB": "Checking the download", then "Unpacking the model", each with its own progress. `lake models pull` prints the same steps.

## 0.3.0 (2026-12-23)

- Search finds more and says where: a word no longer has to be spelled the way it was said ("promise" finds "promised"), not every word you type has to be there, and each result quotes the sentence that fits best. `lake search` prints the time of each moment in its recording.
- Search forgives a typo and a name Lake heard differently: a word nobody said the way you typed it finds the nearest spellings instead.
- Search understands a description: "restaurant Maya recommended" finds the moment she named one, even if nobody said "restaurant" or "recommended". It uses the model Lake already has for sorting memories, on your computer; memories you already have are prepared the first time Lake starts after the update, which takes about half a minute per hour of recordings.
- Search results are moments, not titles: each shows the quote with your words marked and numbers set bold, who said it, the day and how long ago. Click one and the memory opens on that sentence, with a mark on the waveform for every place that fits; the play button on a result plays from there. Results come in one list, the ones with all of your words first; one that only comes close says why ("Heard as …", or close in meaning), and `lake search` prints the same order. Searching waits for a short pause in your typing and never holds up the window.
- Search can be kept to recent memories: the clock in the search field keeps it to the past week, month or year (`lake search --since` and `--until` take any days).
- Lake remembers what you searched for and which result you opened, in your library on this computer, so search can be tuned to how you use it. Nothing is sent anywhere. Settings > Search turns it off and forgets what was kept; deleting a memory takes it out too.

## 0.2.1 (2026-12-22)

- When a new version is out, Lake says so in a pop-up: "An update is available", with Close and Update. Update shows the download's progress and restarts Lake into the new version when it is ready. It never opens over Settings, and never restarts Lake while it records or imports.

## 0.2.0 (2026-12-22)

- Rules has its own page (the bolt in the rail): every rule with a switch and how often it ran this week, what is wrong in a rule file, and the plugins rules can use. Rule runs at the bottom of the page lists every time a rule acted, the latest first, and a memory's page lists them under "What rules did", each with Undo.
- Today no longer has "Done for you". A to-do you tick off moves into a short Done list under Needs you, one thin line each.
- Right-click a memory in the Timeline or a label's list for Delete. Lake asks once before it goes.
- Pick several memories in the list with Cmd-click (Ctrl-click on Windows and Linux) or Shift-click, then label them or delete them together. Esc lets go of them.
- Tags are findable: a memory's page shows its tags, a click on one lists every memory with it, and so does typing `#idea` in Search (`lake list --tag idea`). The rule builder says what a label does and what a tag does where you choose between them.
- Needs you now holds what rules put there, and a to-do ticked off on Today or on a memory's page stays ticked after a restart.
- Lake has a new look: the colours of its icon (a dark pond at night, paper by day), and a slim rail down the left instead of the top bar and sidebar. The round button on its edge opens it to show the names beside the icons; while open, drag the edge to make it wider.
- A new Today view opens first. It shows the newest day's memories as cards sorted by label, and a Needs you column with what still wants an answer: things to do, reminders and memories that failed.
- The Droplet icon on the rail carries a dot: green when your Droplet is connected, grey when it is not, red if Lake cannot check USB.
- A right click shows Lake's own menu: Open, Copy title and Show in Finder on a memory, Copy on selected text. The Reload and Inspect Element menu is gone.
- Every page has its name at the top, in the same place.
- The lines between the rail, the list and the memory drag, so a long memory can have more room. Lake remembers the widths, and whether the rail was open.
- The player is part of the memory's page: a larger play button, a strip showing who spoke when, 15-second skips and playback speed.
- In the list a memory's labels are a bar of colour at its left edge.
- The Rules page reads each rule as a sentence, and New rule makes one without writing a file: pick what a condition is about (the words, the label, a tag, the clip length, the source), what to ask of it, and what to do. Conditions chain with AND and OR, where AND binds tighter. Rules made this way are kept in `rules/app.toml` and can be changed or deleted on the page (`lake rules save`, `lake rules remove`).
- Labels of your own: add one in Settings or while making a rule (`lake labels add "Shopping"`). It shows in the rail and on a memory like Lake's four, and is put on a memory by you or by a rule; Lake does not sort into it by itself.
- Saying "remind me", "set a reminder" or "don't let me forget" labels the memory Reminder for certain, by a rule you can switch off (`lake rules off default.remind-me`). Lake's own sorting still finds reminders said in other words.
- What you take back with Undo leaves Rule runs and the memory's page instead of staying there struck through.
- Two more rules are on from the start: a memory labelled Research gets a line in a note called "Reading list", and a memory where you say "note to self" gets the label Notes to self. The notes are in `notes/` in your library and in your notes folder when exporting is on. Rules of your own can add to any note (`note.append`) or run one of your scripts from `scripts/` in your library (`script.run`).
- Needs you: a memory labelled Reminder is put in front of you until you tick it off (`lake needs`, `lake done`), by a rule you can switch off (`lake rules off default.reminders`). Rules of your own can do the same with the `needs-you.add` action, and `lake rules undo` takes back what a rule added.
- Plugins: a folder in `plugins/` in your library can offer rules new actions, with a program per operating system. Lake does not load a plugin that is not for your system (docs/PLUGINS.md).
- Rules: files in `rules/` in your library say what Lake should do when something happens to a memory, for example tag every memory where you say "note to self". Conditions combine word lists, regular expressions, labels, tags, length and time of day with and, or and not; rules can keep state and set each other off. `lake rules` lists, checks, tests and explains them (docs/RULES.md).
- Hooks: `on-import` and `on-export` scripts now run, an `on-export` script can keep a memory out of your notes folder (exit 2), and what an `on-transcript` script answers is used. `lake hooks` shows each script and whether its last run worked, and Try again runs a script that failed without repeating the ones that worked.
- On Windows only `.exe`, `.cmd` and `.bat` files in a hooks folder are run. Before, every file there was treated as a script.
- A to-do you tick off stays ticked: it is saved with the memory and shows as done in its note. `lake done` does the same from a terminal.
- `lake events` prints what happened in your library (a memory imported, ready, changed, deleted, a Droplet plugged in) as one JSON line each, for scripts. `--follow` keeps printing as things happen.

## 0.1.2 (2026-12-21)

- Lake checks for an update every time you open it, not only once a day.
- Check now tells you when a new version is out and waits for you to press Install update. It no longer starts downloading on its own.
- The highlighted word keeps up with the sound on long recordings. On a 5-minute clip it could run 20 seconds ahead of what you heard.
- Click any word in a transcript to play from that word.

## 0.1.1 (2026-12-21)

- A voice you have named is recognised in short clips too. A few seconds of speech used to be too little, so the same person was "Speaker 1" in one clip and their name in the next.
- One person is no longer split into two speakers in a short clip (a shout or a hummed tune used to count as someone else), and pieces of a person Lake knows are joined under their name.
- Lines from a film or TV in the room no longer show up under your name in the middle of the film.
- Memories whose speakers an older version of Lake labelled are labelled again on their own. Names you gave stay.
- Something to add to a list ("we're out of milk, put it on the shopping list") is labelled a Reminder.
- Lake checks for updates on its own unless you turn that off in Settings > Updates. A check sends Lake's version and your kind of computer, nothing else, and Lake still never restarts by itself.
- Every memory now has a label. The labels are Memory, Conversation, Reminder and Research: a conversation, a reminder or something to look up is labelled as that (more than one if it fits), and everything else is a Memory. Before, most short clips had no label at all.
- Idea, List and Media are no longer labels. TV and film in a clip are still found and dimmed in the transcript. Your memories are sorted again on their own; labels you set by hand stay.
- The top bar says Lake. The "Ready" pill is gone: Lake only tells you what it is doing when it is importing or needs something.
- The sidebar shows whether your Droplet is connected, next to the Droplet tab, without opening the tab.
- Search is wider and lines up with the list, and Record and Import are named, not just icons.
- The Droplet tab and the Updates section of Settings have their proper look again (a slip in the stylesheet had stripped it in 0.1.0).

## 0.1.0 (2026-12-20)

- Settings has an "Open Lake at login" switch.
- On a Mac, one line in Terminal installs Lake or replaces the copy you have, and can turn on automatic updates, opening at login and the Dock icon: see "Install" in the README.
- The program is called Lake everywhere on a Mac and on Windows, also in Activity Monitor and Task Manager (it was "lake-desktop").
- Transcripts no longer lose whole sentences: the recogniser now hears half a second around each stretch of speech, which it needs to start cleanly.
- Speaker names are remembered more carefully: labelling a memory again no longer counts a voice twice, and renaming a speaker takes the voice back from the old name.
- Short clips can show more than one speaker.
- Transcribing a memory again keeps the title you typed.
- Cleaning the audio of a long recording uses a third of the memory and is faster.
- The speaker list no longer shows voices with almost no speech.
- Lake tells a film or TV in the room from people talking. The TV's words are dimmed in the transcript and no longer become action items, people or the title.
- Titles are the first thing you actually said. Humming, counting in and "Dr." no longer make a title, and a clip with no words is called "No speech".
- Memories sorted by an older version of Lake are sorted again on their own. Labels and titles you set by hand stay.
- Droplet clips are safer to sync. A clip is removed from the Droplet only after Lake has written it to the disk and read it back identical, a clip can no longer be mistaken for an earlier one with the same number, and no clip file is ever overwritten.
- Memories from a Droplet show when they were recorded, not when they were synced (also the ones already in your library), and Lake sets the Droplet's clock at every sync.
- Loud knocks and button clicks in Droplet clips are no longer clipped: the level is held just under full scale instead.
- Lake updates itself. It can check once a day, downloads in the background, verifies every update against Lake's release key, and installs when you quit or click Restart to update. It never restarts on its own, or while it records, imports, downloads a model or syncs a Droplet.
- Updates and speech models download on slow connections too: there is no time limit while data keeps arriving, and a model download that breaks off continues where it stopped.
- Importing audio that is already in your library opens the memory you have instead of making a second one.
- Settings has an Updates section: the version, automatic checks, the Stable or Beta channel, and Check now.
- Record from the microphone, import audio files, and read searchable transcripts, all on this computer.
