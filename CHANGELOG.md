# Changelog

What changed in each Lake release, newest first. Add a line under **Unreleased**
with every change people will notice; the Cut release workflow moves those lines
under the new version. Lake shows them in Settings > Updates as "What's new", so
write for the person using Lake: one plain sentence per line, starting with "- ".

## Unreleased

- Lake has a new look: the colours of its icon (a dark pond at night, paper by day), and a slim rail down the left instead of the top bar and sidebar. The round button on its edge opens it to show the names beside the icons; while open, drag the edge to make it wider.
- A new Today view opens first. It shows the newest day's memories as cards sorted by label, and a Needs you column with what still wants an answer: things to do, reminders and memories that failed.
- The Droplet icon on the rail carries a dot: green when your Droplet is connected, grey when it is not, red if Lake cannot check USB.
- A right click shows Lake's own menu: Open, Copy title and Show in Finder on a memory, Copy on selected text. The Reload and Inspect Element menu is gone.
- Every page has its name at the top, in the same place.
- The lines between the rail, the list and the memory drag, so a long memory can have more room. Lake remembers the widths, and whether the rail was open.
- The player is part of the memory's page: a larger play button, a strip showing who spoke when, 15-second skips and playback speed.
- A to-do you tick on a memory's page leaves Needs you, and stays ticked while you look at other memories, until you quit Lake.
- In the list a memory's labels are a bar of colour at its left edge.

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
