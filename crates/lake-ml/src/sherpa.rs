//! Speech recognition through sherpa-onnx: Parakeet TDT (transducer),
//! Whisper and Moonshine models, with Silero VAD to cut the audio into
//! speech regions first.
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Result};
use lake_core::engines::Transcriber;
use lake_core::transcript::{Segment, Transcript, Word};
use sherpa_onnx::{
    OfflineModelConfig, OfflineMoonshineModelConfig, OfflineRecognizer, OfflineRecognizerConfig,
    OfflineTransducerModelConfig, OfflineWhisperModelConfig, SileroVadModelConfig, VadModelConfig,
    VoiceActivityDetector,
};

use crate::models::ModelSpec;

pub const RATE: i32 = 16_000;
const VAD_WINDOW: usize = 512;
/// A speech region longer than this is cut by the VAD (Parakeet's attention
/// window is far longer, Whisper's is 30 s).
const MAX_SPEECH_S: f32 = 28.0;

pub struct SherpaTranscriber {
    rec: OfflineRecognizer,
    vad_model: Option<PathBuf>,
    model_id: String,
    kind: String,
    threads: i32,
}

fn s(p: &Path) -> Option<String> {
    Some(p.to_string_lossy().into_owned())
}

impl SherpaTranscriber {
    /// `model_dir` holds the files the spec names; `vad` is the Silero model.
    pub fn load(
        spec: &ModelSpec,
        model_dir: &Path,
        vad: Option<&Path>,
        threads: usize,
    ) -> Result<Self> {
        let threads = if threads == 0 {
            (std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .saturating_sub(2))
            .clamp(1, 8) as i32
        } else {
            threads as i32
        };
        let file = |role: &str| -> Result<PathBuf> {
            let name = spec
                .files
                .get(role)
                .ok_or_else(|| anyhow!("model {} has no '{role}' file", spec.id))?;
            let p = model_dir.join(name);
            if !p.exists() {
                bail!("model file missing: {}", p.display());
            }
            Ok(p)
        };
        let mut model_config = OfflineModelConfig {
            tokens: s(&file("tokens")?),
            num_threads: threads,
            debug: false,
            provider: Some("cpu".into()),
            ..Default::default()
        };
        match spec.kind.as_str() {
            "asr-transducer" => {
                model_config.transducer = OfflineTransducerModelConfig {
                    encoder: s(&file("encoder")?),
                    decoder: s(&file("decoder")?),
                    joiner: s(&file("joiner")?),
                };
                model_config.model_type = Some("nemo_transducer".into());
            }
            "asr-whisper" => {
                model_config.whisper = OfflineWhisperModelConfig {
                    encoder: s(&file("encoder")?),
                    decoder: s(&file("decoder")?),
                    language: Some(String::new()),
                    task: Some("transcribe".into()),
                    tail_paddings: -1,
                    enable_token_timestamps: true,
                    enable_segment_timestamps: false,
                };
            }
            "asr-moonshine" => {
                model_config.moonshine = OfflineMoonshineModelConfig {
                    preprocessor: s(&file("preprocessor")?),
                    encoder: s(&file("encoder")?),
                    uncached_decoder: spec
                        .files
                        .get("uncached_decoder")
                        .map(|f| model_dir.join(f).to_string_lossy().into_owned()),
                    cached_decoder: spec
                        .files
                        .get("cached_decoder")
                        .map(|f| model_dir.join(f).to_string_lossy().into_owned()),
                    merged_decoder: spec
                        .files
                        .get("merged_decoder")
                        .map(|f| model_dir.join(f).to_string_lossy().into_owned()),
                };
            }
            other => bail!("unsupported model kind {other}"),
        }
        let config = OfflineRecognizerConfig {
            model_config,
            decoding_method: Some("greedy_search".into()),
            max_active_paths: 4,
            ..Default::default()
        };
        let rec = OfflineRecognizer::create(&config).ok_or_else(|| {
            anyhow!(
                "sherpa-onnx could not load model {} from {}",
                spec.id,
                model_dir.display()
            )
        })?;
        Ok(SherpaTranscriber {
            rec,
            vad_model: vad.map(|p| p.to_path_buf()),
            model_id: spec.id.clone(),
            kind: spec.kind.clone(),
            threads,
        })
    }

    fn vad(&self) -> Option<VoiceActivityDetector> {
        let model = self.vad_model.as_ref()?;
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: s(model),
                threshold: 0.5,
                min_silence_duration: 0.5,
                min_speech_duration: 0.25,
                window_size: VAD_WINDOW as i32,
                max_speech_duration: MAX_SPEECH_S,
            },
            sample_rate: RATE,
            num_threads: 1,
            provider: Some("cpu".into()),
            debug: false,
            ..Default::default()
        };
        VoiceActivityDetector::create(&config, 60.0)
    }

    /// Speech regions as (start sample, samples). Without a VAD model: fixed
    /// windows cut at the quietest point near the window end.
    fn regions(&self, pcm: &[f32]) -> Vec<(usize, Vec<f32>)> {
        if let Some(vad) = self.vad() {
            let mut out = Vec::new();
            let mut pos = 0;
            while pos < pcm.len() {
                let end = (pos + VAD_WINDOW).min(pcm.len());
                let mut chunk = pcm[pos..end].to_vec();
                if chunk.len() < VAD_WINDOW {
                    chunk.resize(VAD_WINDOW, 0.0);
                }
                vad.accept_waveform(&chunk);
                while !vad.is_empty() {
                    if let Some(seg) = vad.front() {
                        out.push((seg.start().max(0) as usize, seg.samples().to_vec()));
                    }
                    vad.pop();
                }
                pos = end;
            }
            vad.flush();
            while !vad.is_empty() {
                if let Some(seg) = vad.front() {
                    out.push((seg.start().max(0) as usize, seg.samples().to_vec()));
                }
                vad.pop();
            }
            if !out.is_empty() {
                return out;
            }
        }
        // fallback: windows of MAX_SPEECH_S cut at a quiet point
        let win = (MAX_SPEECH_S * RATE as f32) as usize;
        let search = 4 * RATE as usize;
        let mut out = Vec::new();
        let mut pos = 0;
        while pos < pcm.len() {
            let mut end = (pos + win).min(pcm.len());
            if end < pcm.len() {
                let lo = end.saturating_sub(search).max(pos + 1);
                let mut best = (f32::MAX, end);
                let step = 320;
                let mut i = lo;
                while i + step <= end {
                    let e: f32 = pcm[i..i + step].iter().map(|v| v * v).sum();
                    if e < best.0 {
                        best = (e, i + step / 2);
                    }
                    i += step;
                }
                end = best.1;
            }
            out.push((pos, pcm[pos..end].to_vec()));
            pos = end;
        }
        out
    }

    fn decode_region(&self, samples: &[f32], offset_ms: u32) -> Option<Segment> {
        let stream = self.rec.create_stream();
        stream.accept_waveform(RATE, samples);
        self.rec.decode(&stream);
        let r = stream.get_result()?;
        let text = r.text.trim().to_string();
        if text.is_empty() {
            return None;
        }
        let end_ms = offset_ms + (samples.len() as u64 * 1000 / RATE as u64) as u32;
        let words = words_from_tokens(
            &r.tokens,
            r.timestamps.as_deref(),
            r.durations.as_deref(),
            offset_ms,
            end_ms,
        );
        Some(Segment {
            start_ms: offset_ms,
            end_ms,
            text,
            speaker: None,
            speaker_id: None,
            words,
        })
    }
}

/// Merge sub-word tokens into words. Transducer tokens start a word with "▁",
/// Whisper byte-level tokens with a space.
fn words_from_tokens(
    tokens: &[String],
    times: Option<&[f32]>,
    durs: Option<&[f32]>,
    offset_ms: u32,
    end_ms: u32,
) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    // A bare "▁" (SentencePiece emits one before digits and some symbols)
    // carries no text but still opens the next word.
    let mut boundary = false;
    for (i, tok) in tokens.iter().enumerate() {
        let starts_word =
            boundary || tok.starts_with('▁') || tok.starts_with(' ') || words.is_empty();
        let piece = tok.trim_start_matches('▁').trim_start();
        if piece.is_empty() {
            boundary = boundary || tok.starts_with('▁') || tok.starts_with(' ');
            continue;
        }
        boundary = false;
        let t0 = times
            .and_then(|t| t.get(i))
            .map(|t| offset_ms + (t * 1000.0) as u32)
            .unwrap_or(offset_ms);
        let t1 = match durs.and_then(|d| d.get(i)) {
            Some(d) if *d > 0.0 => t0 + (d * 1000.0) as u32,
            _ => times
                .and_then(|t| t.get(i + 1))
                .map(|t| offset_ms + (t * 1000.0) as u32)
                .unwrap_or(end_ms),
        };
        if starts_word || words.is_empty() {
            words.push(Word {
                start_ms: t0,
                end_ms: t1.max(t0),
                text: piece.to_string(),
                confidence: None,
            });
        } else if let Some(w) = words.last_mut() {
            w.text.push_str(piece);
            w.end_ms = w.end_ms.max(t1);
        }
    }
    // strip punctuation-only "words" glued by whisper tokenisation
    words.retain(|w| w.text.chars().any(|c| c.is_alphanumeric()));
    words
}

impl Transcriber for SherpaTranscriber {
    fn id(&self) -> &str {
        "sherpa-onnx"
    }

    fn model(&self) -> &str {
        &self.model_id
    }

    fn transcribe(
        &self,
        pcm: &[f32],
        _language: Option<&str>,
        progress: &mut dyn FnMut(f32),
    ) -> Result<Transcript> {
        let mut t = Transcript::new(self.id(), &self.model_id);
        if pcm.is_empty() {
            return Ok(t);
        }
        let regions = self.regions(pcm);
        let total = pcm.len() as f32;
        let _ = (&self.kind, self.threads);
        for (start, samples) in regions {
            let offset_ms = (start as u64 * 1000 / RATE as u64) as u32;
            if let Some(seg) = self.decode_region(&samples, offset_ms) {
                t.segments.push(seg);
            }
            progress(((start + samples.len()) as f32 / total).min(1.0));
        }
        progress(1.0);
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::words_from_tokens;

    fn toks(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn bare_marker_opens_a_word_before_digits() {
        let t = toks(&["▁cable", "▁of", "▁", "1", "8", "5", "8", ".", "▁For"]);
        let times: Vec<f32> = (0..t.len()).map(|i| i as f32 * 0.1).collect();
        let words = words_from_tokens(&t, Some(&times), None, 0, 1000);
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["cable", "of", "1858.", "For"]);
        assert_eq!(words[2].start_ms, 300);
        assert!(words[2].end_ms >= 700);
    }

    #[test]
    fn whisper_space_tokens_split_words() {
        let t = toks(&[" Hello", ",", " world", "!"]);
        let words = words_from_tokens(&t, None, None, 0, 1000);
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["Hello,", "world!"]);
    }
}
