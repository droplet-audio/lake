// Parakeet v3 (Core ML, through FluidAudio) as Lake's recogniser. The model
// is read from a folder in the app; nothing is downloaded.
import FluidAudio
import Foundation
import LakeBridge

private final class Box: @unchecked Sendable {
    var answer: Result<HeardTranscript, Error> = .success(HeardTranscript(language: nil, segments: []))
}

public final class ParakeetTranscriber: Transcribing, @unchecked Sendable {
    public let engine = "fluidaudio"
    public let model = "parakeet-tdt-0.6b-v3-coreml"
    private let asr: AsrManager

    /// The files `scripts/fetch-model.sh` puts in the app.
    public static let files = [
        "Preprocessor.mlmodelc", "Encoder.mlmodelc", "Decoder.mlmodelc",
        "JointDecisionv3.mlmodelc", "parakeet_vocab.json",
    ]

    public static func isPresent(in folder: URL) -> Bool {
        files.allSatisfy { FileManager.default.fileExists(atPath: folder.appendingPathComponent($0).path) }
    }

    /// Loads the model (seconds; the first time on a phone Core ML also
    /// prepares it for that phone, which takes longer).
    public init(modelFolder: URL) async throws {
        let models = try AsrModels.loadLocal(from: modelFolder, version: .v3)
        asr = AsrManager(config: .default)
        try await asr.loadModels(models)
    }

    /// Called by Lake's pipeline on its own thread, which waits here.
    public func transcribe(_ samples: UnsafeBufferPointer<Float>) throws -> HeardTranscript {
        let audio = Array(samples)
        let asr = asr
        let done = DispatchSemaphore(value: 0)
        let box = Box()
        Task.detached {
            do {
                var state = TdtDecoderState.make()
                let heard = try await asr.transcribe(audio, decoderState: &state)
                let words = buildWordTimings(from: heard.tokenTimings ?? []).map {
                    HeardTranscript.Word(
                        startMs: Int($0.startTime * 1000), endMs: Int($0.endTime * 1000), text: $0.word)
                }
                box.answer = .success(HeardTranscript(language: nil, words: words))
            } catch ASRError.invalidAudioData {
                // too short to hold a word: nothing was said
            } catch {
                box.answer = .failure(error)
            }
            done.signal()
        }
        done.wait()
        return try box.answer.get()
    }
}
