# Changelog

What changed in each Lake release, newest first. Add a line under **Unreleased**
with every change people will notice; `just release <version>` moves those lines
under the new version. Lake shows them in Settings > Updates as "What's new", so
write for the person using Lake: one plain sentence per line, starting with "- ".

## Unreleased

- Transcripts no longer lose whole sentences: the recogniser now hears half a second around each stretch of speech, which it needs to start cleanly.
- Speaker names are remembered more carefully: labelling a memory again no longer counts a voice twice, and renaming a speaker takes the voice back from the old name.
- Short clips can show more than one speaker.
- Transcribing a memory again keeps the title you typed.
- Cleaning the audio of a long recording uses a third of the memory and is faster.
- The speaker list no longer shows voices with almost no speech.
- Lake updates itself. It can check once a day, downloads in the background, verifies every update against Lake's release key, and installs when you quit or click Restart to update. It never restarts on its own, or while it records, imports or downloads a model.
- Settings has an Updates section: the version, automatic checks, the Stable or Beta channel, and Check now.
- Record from the microphone, import audio files, and read searchable transcripts, all on this computer.
