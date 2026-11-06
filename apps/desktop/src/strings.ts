// Every user-facing string, in one place. Components never contain literals.

export const strings = {
  appName: "Lake",

  sidebar: {
    timeline: "Timeline",
    categories: "Categories",
    settings: "Settings",
    settingsHint: "Settings",
    library: "Library",
    showIn: {
      macos: "Show in Finder",
      windows: "Show in Explorer",
      linux: "Show in Files",
    },
  },

  topbar: {
    importButton: "Import…",
    importHint: "Import audio files (or drop them anywhere)",
    record: "Record",
    recordHint: "Record from the microphone (R)",
    stop: "Stop",
    stopHint: "Stop and save the recording (R)",
    recording: "Recording",
    starting: "Opening the microphone…",
    cancelHint: "Cancel",
    recordingFrom: (device: string) => `Recording from ${device}`,
    searchPlaceholder: "Search",
    searchLabel: "Search memories",
    shortcutMac: "⌘K",
    shortcutOther: "Ctrl K",
    clearSearch: "Clear search",
  },

  status: {
    ready: "Ready",
    importing: (queued: number, stage: string) => `Importing · ${queued} queued · ${stage}`,
    attention: (message: string) => `Needs attention: ${message}`,
    downloadModel: "Download the speech model",
    retryModel: "Retry",
    label: "Status",
  },

  list: {
    today: "Today",
    yesterday: "Yesterday",
    transcribing: "Transcribing…",
    labelling: "Labelling…",
    failed: "Failed",
    results: "Results",
    noResults: (query: string) => `Nothing matches “${query}”.`,
    noneInCategory: "No memories in this category yet.",
    inProgressTitle: "In progress",
    memoriesLabel: "Memories",
  },

  empty: {
    title: "Record something, or drop an audio file here",
    body: "Lake transcribes it on this computer and files it as a memory. Nothing leaves your Mac or PC.",
    record: "Record",
    button: "Import…",
  },

  drop: {
    title: "Drop to import",
    body: "Audio and video files, or a folder of them.",
  },

  modelCard: {
    title: "Download the speech model",
    body: (name: string, size: string) =>
      `Lake needs ${name} (${size}) to transcribe on this computer. It downloads once and stays on this computer.`,
    bodyUnknown: "Lake needs a speech model to transcribe on this computer. It downloads once and stays on this computer.",
    button: "Download",
    starting: "Starting the download…",
    downloading: (done: string, total: string) => `Downloading · ${done} of ${total}`,
    finished: "Installed. Lake is ready.",
    failed: (message: string) => `The download failed: ${message}`,
  },

  detail: {
    placeholder: "Select a memory to read it.",
    titleLabel: "Title",
    titleHint: "Click to edit",
    categoryLabel: "Category",
    noCategory: "No category",
    guess: (percent: number) => `Lake's guess · ${percent}%`,
    guessNoConfidence: "Lake's guess",
    summary: "Summary",
    noSummary: "No summary yet.",
    actions: "Actions",
    transcript: "Transcript",
    transcribing: "Lake is transcribing this memory. The transcript appears here when it is done.",
    labelling: "Lake is labelling this memory. The summary and category appear here in a moment.",
    failedTitle: "This memory could not be processed.",
    failedRetry: "Try again",
    audioUnavailable: "The audio file is not available.",
    play: "Play",
    pause: "Pause",
    waveformLabel: "Waveform, click to seek",
    seekTo: (time: string) => `Jump to ${time}`,
    speakerUnknown: "Speaker",
    provenance: (engine: string, model: string) => `Transcribed with ${engine} · ${model}`,
    provenanceUnknown: "Not transcribed yet",
    transcribeSeconds: (seconds: number) => `in ${seconds} s`,
    delete: "Delete",
    deleteConfirm: "Delete this memory and its audio?",
    deleteYes: "Delete",
    deleteNo: "Keep",
    showFiles: "Show files",
    language: (code: string) => code.toUpperCase(),
    source: (name: string) => name,
    estimatedStart: "start estimated",
  },

  settings: {
    title: "Settings",
    saved: "Saved",
    library: {
      title: "Library",
      pathLabel: "Memories are stored in",
      version: (v: string) => `Lake ${v}`,
    },
    export: {
      title: "Export",
      enabled: "Write every memory to a notes folder",
      folder: "Folder",
      choose: "Choose…",
      noFolder: "No folder chosen",
      subfolder: "Sub-folder for Lake's notes",
      template: "Template",
      templateObsidian: "Obsidian",
      templateMarkdown: "Markdown",
      attachAudio: "Attach the audio to each note",
      exportAll: "Export all now",
      exported: (n: number) => `${n} notes written.`,
    },
    categories: {
      title: "Categories",
      hint: "Lake files each memory under one of these. The description tells it what belongs there.",
      name: "Name",
      description: "Description",
      add: "Add category",
      remove: "Remove",
    },
    models: {
      title: "Models",
      installed: "Installed",
      download: "Download",
      downloading: "Downloading…",
      size: (mb: string) => mb,
      default: "Default",
    },
    maintenance: {
      title: "Maintenance",
      reindex: "Rebuild index",
      reindexHint: "Re-reads every memory from disk. Safe to run any time.",
      reindexed: (n: number) => `${n} memories indexed.`,
    },
  },

  notice: {
    dismiss: "Dismiss",
    recordingTooShort: "That recording was too short to keep.",
    recordingSaved: (duration: string) => `Recording saved (${duration}). Lake is transcribing it.`,
    imported: (n: number) => (n === 1 ? "1 file queued." : `${n} files queued.`),
    nothingImported: "No audio files were found in what you dropped.",
  },

  dialog: {
    importTitle: "Import audio",
    audioFilter: "Audio",
    folderTitle: "Choose a folder",
  },

  a11y: {
    sidebar: "Library navigation",
    list: "Memories",
    detail: "Memory",
    statusPill: "Status",
    selected: "Selected",
    categoryCount: (name: string, n: number) => `${name}, ${n}`,
  },
} as const;

export type Strings = typeof strings;
