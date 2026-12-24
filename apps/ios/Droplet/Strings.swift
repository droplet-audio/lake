// Every word the app shows.
import Foundation

enum Strings {
    static let appName = "Droplet"
    static let today = "Today"
    static let timings = "Timings"
    static let droplet = "Droplet"

    static let emptyTitle = "Nothing yet"
    static let emptyBody = "Press the button on your Droplet, or simulate a press from the Droplet tab."
    static let emptyBodyNoClips =
        "Press the button on your Droplet. To try the app without one, add a few of your clips on the Droplet tab and simulate a press."
    static let goAddClips = "Add clips"
    static let arriving = "Arriving"
    static let firstWords = "First words, from one microphone"
    static let estimatedTime = "Time estimated"

    static let preparing = "Getting the speech model ready"
    static let preparingFirstTime = "The first start takes a minute or two."
    static let noModel = "The speech model is not in this build. Run the demo script again."
    static func failed(_ why: String) -> String { "Something went wrong: \(why)" }

    static let play = "Play"
    static let pause = "Pause"
    static let noTranscript = "No words were heard."
    static let rename = "Rename"
    static let delete = "Delete"
    static let deleteQuestion = "Delete this memory? Its audio and transcript go too."
    static let cancel = "Cancel"
    static let save = "Save"
    static let title = "Title"
    static let askCloud = "Ask a cloud model"

    static let cloudTitle = "Send this memory out?"
    static let cloudBody =
        "Everything so far happened on this phone. A cloud model could summarise or answer questions about this memory, and for that its transcript would leave the phone. The audio would stay here."
    static let cloudWhat = "What would be sent"
    static let cloudOnce = "Send once"
    static let cloudNotNow = "Not now"
    static let cloudNotConnected = "Not connected in this demo"

    static let simulate = "Simulate a press"
    static func simulateBody(_ clips: Int) -> String {
        "Plays one of the \(clips == 1 ? "1 clip" : "\(clips) clips") in this demo through the same code a real Droplet uses."
    }
    static let noDemoClips =
        "No clips are in this demo yet, so there is nothing for a simulated press to play. Add your own: AirDrop clip files (.drp) from your Mac and choose Droplet, or pick them from Files. They stay on this phone."
    /// What a file must be, said when one was refused.
    static let whatAClipIs =
        "A clip is a .drp file: the ones Lake keeps in its library under droplet, in a folder named raw, or one saved by droplet_sync.py. Sound files (FLAC, WAV, M4A) cannot be played as a press."
    static let addClips = "Add clips from Files"
    static func clipsAdded(_ added: Int, known: Int, refused: Int, unread: Int) -> String {
        var parts = [added == 1 ? "1 clip added." : "\(added) clips added."]
        if known > 0 { parts.append(known == 1 ? "1 was here already." : "\(known) were here already.") }
        if unread > 0 {
            parts.append(unread == 1 ? "1 file could not be read." : "\(unread) files could not be read.")
        }
        if refused > 0 {
            parts.append(refused == 1 ? "1 file is not a Droplet clip." : "\(refused) files are not Droplet clips.")
            parts.append(whatAClipIs)
        }
        return parts.joined(separator: " ")
    }
    static let scenario = "Arrives"
    static let scenarioInstant = "At once"
    static let scenarioRadio = "At Bluetooth speed"
    static let wholeFirst = "Whole clip only (no first words)"

    static let pair = "Set up a Droplet"
    static let pairBody = "Hold the Droplet near the phone. On the dev kit, press Button 2 first."
    static let forget = "Forget this Droplet"
    static let notPaired = "No Droplet set up"
    static let waiting = "Waiting for the Droplet"
    static let connected = "Connected"
    static let fetching = "Fetching a clip"
    static let bluetoothOff = "Bluetooth is off"
    static let lastProblem = "Last problem"

    static let timingsEmpty = "A row appears here for every clip that arrives."
    static let shareTimings = "Share the timings file"
    static let clearTimings = "Clear"
    static let firstText = "First words"
    static let whole = "Whole clip"
    static let total = "Done"
    static let speed = "Speed"
    static let recogniser = "Recogniser"
    static let stillSimulated = "Simulated"

    static func label(_ label: String) -> String {
        switch label {
        case "reminder": return "Reminder"
        case "research": return "Research"
        case "conversation": return "Conversation"
        case "memory": return "Memory"
        default: return label.prefix(1).uppercased() + label.dropFirst()
        }
    }

    static func seconds(_ ms: Double?) -> String {
        guard let ms = ms else { return "–" }
        return String(format: "%.1f s", ms / 1000)
    }
}
