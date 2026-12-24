import { useCallback, useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import type { Peaks } from "../api/types";
import { formatDuration } from "../lib/format";
import { holdInMemory } from "../lib/heldAudio";
import { strings } from "../strings";
import { PauseIcon, PlayIcon } from "./Icons";

export interface PlayerHandle {
  toggle(): void;
  seek(ms: number): void;
  /** Jump to a place and start playing there. */
  playFrom(ms: number): void;
}

/** A stretch of the recording where one person speaks, for the strip under the waveform. */
export interface StripPart {
  start_ms: number;
  end_ms: number;
  color: string;
}

const RATES = [1, 1.25, 1.5, 2];
const SKIP_MS = 15_000;
const NO_TICKS: number[] = [];

interface Props {
  /** Who spoke when; empty when Lake has not told the voices apart. */
  strip: StripPart[];
  /** Places a search found, drawn as ticks over the waveform. */
  ticks?: number[];
  /** Where the Droplet's button was pressed, drawn as a flag over the waveform. */
  pressMs?: number | null;
  src: string | null;
  /** What to say when there is nothing to play, if not that the file is missing. */
  unavailable?: string;
  peaks: Peaks | null;
  durationMs: number;
  onTime: (ms: number) => void;
  /** Audio started playing. */
  onPlayed?: () => void;
  ref: Ref<PlayerHandle>;
}

function drawWave(canvas: HTMLCanvasElement, peaks: Peaks | null, progress: number, playedColor: string, mutedColor: string, alpha: number) {
  const dpr = window.devicePixelRatio || 1;
  const w = canvas.clientWidth;
  const h = canvas.clientHeight;
  if (w === 0 || h === 0) return;
  if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
  }
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  const mid = h / 2;
  const playedX = progress * w;

  if (!peaks || peaks.values.length === 0) {
    ctx.globalAlpha = alpha;
    ctx.fillStyle = mutedColor;
    ctx.fillRect(0, mid - 0.5, w, 1);
    ctx.globalAlpha = 1;
  } else {
    const n = peaks.values.length;
    const step = w / n;
    const bar = Math.max(1, step * 0.6);
    for (let i = 0; i < n; i++) {
      const [mn, mx] = peaks.values[i];
      const x = i * step;
      const top = mid - Math.max(0, mx) * (mid - 2);
      const bottom = mid + Math.max(0, -mn) * (mid - 2);
      const played = x + bar <= playedX;
      ctx.globalAlpha = played ? 1 : alpha;
      ctx.fillStyle = played ? playedColor : mutedColor;
      ctx.fillRect(x, top, bar, Math.max(1, bottom - top));
    }
    ctx.globalAlpha = 1;
  }

  if (progress > 0) {
    ctx.fillStyle = playedColor;
    ctx.fillRect(Math.min(w - 1, playedX), 0, 1, h);
  }
}

export function Player({ strip, ticks = NO_TICKS, pressMs = null, src, unavailable, peaks, durationMs, onTime, onPlayed, ref }: Props) {
  const audioRef = useRef<HTMLAudioElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const [playing, setPlaying] = useState(false);
  const [timeMs, setTimeMs] = useState(0);
  const [failed, setFailed] = useState(false);
  // Where the player could not load `src` itself (Linux, see lib/heldAudio): the same
  // recording held in memory.
  const [held, setHeld] = useState<{ src: string; url: string } | null>(null);
  const holding = useRef<string | null>(null);
  const [rate, setRate] = useState(1);
  const lastBucket = useRef(-1);

  const report = useCallback(
    (ms: number) => {
      const bucket = Math.floor(ms / 100);
      if (bucket === lastBucket.current) return;
      lastBucket.current = bucket;
      setTimeMs(ms);
      onTime(ms);
    },
    [onTime],
  );

  const draw = useCallback(() => {
    const canvas = canvasRef.current;
    const wrap = wrapRef.current;
    if (!canvas || !wrap) return;
    const a = audioRef.current;
    const ms = a ? a.currentTime * 1000 : 0;
    const progress = durationMs > 0 ? Math.min(1, ms / durationMs) : 0;
    const played = getComputedStyle(wrap).color;
    const muted = getComputedStyle(canvas).color;
    const alpha = parseFloat(getComputedStyle(canvas).getPropertyValue("--wave-alpha")) || 0.3;
    drawWave(canvas, peaks, progress, played, muted, alpha);
  }, [peaks, durationMs]);

  const seek = useCallback(
    (ms: number) => {
      const a = audioRef.current;
      if (!a) return;
      const clamped = Math.max(0, Math.min(durationMs, ms));
      a.currentTime = clamped / 1000;
      lastBucket.current = -1;
      report(clamped);
      draw();
    },
    [durationMs, report, draw],
  );

  const toggle = useCallback(() => {
    const a = audioRef.current;
    if (!a || !src || failed) return;
    if (a.paused) {
      // A refused play() (autoplay policy, interrupted load) just leaves us paused;
      // a format the webview cannot decode arrives as the element's error event.
      a.play().catch(() => undefined);
    } else {
      a.pause();
    }
  }, [src, failed]);

  const skip = (ms: number) => seek((audioRef.current?.currentTime ?? 0) * 1000 + ms);
  const nextRate = () => {
    const next = RATES[(RATES.indexOf(rate) + 1) % RATES.length];
    setRate(next);
    if (audioRef.current) audioRef.current.playbackRate = next;
  };

  const playFrom = useCallback(
    (ms: number) => {
      seek(ms);
      const a = audioRef.current;
      if (a && src && !failed) a.play().catch(() => undefined);
    },
    [seek, src, failed],
  );

  useImperativeHandle(ref, () => ({ toggle, seek, playFrom }), [toggle, seek, playFrom]);

  // The webview could not load the audio. Once per file, fetch it and play that; if that
  // fails too, there is nothing to play.
  const onLoadError = useCallback(() => {
    if (!src || holding.current === src) {
      setFailed(true);
      return;
    }
    holding.current = src;
    holdInMemory(src).then(
      (url) => {
        if (holding.current === src) setHeld({ src, url });
        else URL.revokeObjectURL(url);
      },
      () => {
        if (holding.current === src) setFailed(true);
      },
    );
  }, [src]);
  useEffect(() => {
    if (!held) return;
    return () => URL.revokeObjectURL(held.url);
  }, [held]);
  // the player is gone: a fetch still on its way must not leave its copy behind
  useEffect(
    () => () => {
      holding.current = null;
    },
    [],
  );

  // Animation loop while playing; a single draw otherwise.
  useEffect(() => {
    if (!playing) {
      draw();
      return;
    }
    const frame = { id: 0 };
    const loop = () => {
      const a = audioRef.current;
      if (a) {
        report(a.currentTime * 1000);
        draw();
      }
      frame.id = requestAnimationFrame(loop);
    };
    frame.id = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(frame.id);
  }, [playing, draw, report]);

  // Redraw on resize and theme change.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ro = new ResizeObserver(() => draw());
    ro.observe(canvas);
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = () => draw();
    mq.addEventListener("change", onChange);
    return () => {
      ro.disconnect();
      mq.removeEventListener("change", onChange);
    };
  }, [draw]);

  const onWaveClick = (e: React.MouseEvent<HTMLDivElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    if (rect.width === 0) return;
    seek(((e.clientX - rect.left) / rect.width) * durationMs);
  };

  const onWaveKey = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const a = audioRef.current;
    if (!a) return;
    if (e.key === "ArrowRight") {
      e.preventDefault();
      seek(a.currentTime * 1000 + 5000);
    } else if (e.key === "ArrowLeft") {
      e.preventDefault();
      seek(a.currentTime * 1000 - 5000);
    } else if (e.key === "Home") {
      e.preventDefault();
      seek(0);
    }
  };

  const ready = !!src && !failed;
  return (
    <div className="player">
      <button
        type="button"
        className="player__button"
        aria-label={playing ? strings.detail.pause : strings.detail.play}
        disabled={!ready}
        onClick={toggle}
      >
        {playing ? <PauseIcon /> : <PlayIcon />}
      </button>
      <div className="player__main">
        <div
          ref={wrapRef}
          className="player__wave-wrap"
          role="slider"
          tabIndex={0}
          aria-label={strings.detail.waveformLabel}
          aria-valuemin={0}
          aria-valuemax={Math.round(durationMs / 1000)}
          aria-valuenow={Math.round(timeMs / 1000)}
          aria-valuetext={formatDuration(timeMs)}
          onClick={onWaveClick}
          onKeyDown={onWaveKey}
        >
          <canvas ref={canvasRef} className="player__wave" />
          {durationMs > 0 && pressMs !== null && (
            <span
              className="player__press"
              title={strings.detail.pressedOnWave(formatDuration(pressMs))}
              style={{ left: `${Math.min(100, (pressMs / durationMs) * 100)}%` }}
            />
          )}
          {durationMs > 0 &&
            ticks.map((ms, i) => (
              <span key={i} className="player__tick" title={strings.search.foundHere} style={{ left: `${Math.min(100, (ms / durationMs) * 100)}%` }} />
            ))}
        </div>
        {strip.length > 0 && durationMs > 0 && (
          <div className="player__strip" title={strings.detail.whoSpoke} aria-hidden="true">
            {strip.map((p, i) => (
              <span
                key={i}
                style={{
                  left: `${(p.start_ms / durationMs) * 100}%`,
                  width: `${(Math.max(0, p.end_ms - p.start_ms) / durationMs) * 100}%`,
                  background: p.color,
                }}
              />
            ))}
          </div>
        )}
        <div className="player__bar">
          <span className="player__time mono">
            {formatDuration(timeMs)} / {formatDuration(durationMs)}
          </span>
          {!ready && <span className="faint">{(!src && unavailable) || strings.detail.audioUnavailable}</span>}
          <span className="player__spacer" />
          <button type="button" className="player__step" aria-label={strings.detail.back15} disabled={!ready} onClick={() => skip(-SKIP_MS)}>
            {strings.detail.back15Short}
          </button>
          <button type="button" className="player__step" aria-label={strings.detail.forward15} disabled={!ready} onClick={() => skip(SKIP_MS)}>
            {strings.detail.forward15Short}
          </button>
          <button type="button" className="player__step" title={strings.detail.speedHint} disabled={!ready} onClick={nextRate}>
            {strings.detail.speed(rate)}
          </button>
        </div>
      </div>
      {src && (
        <audio
          ref={audioRef}
          src={held?.src === src ? held.url : src}
          preload="metadata"
          onPlay={() => {
            setPlaying(true);
            onPlayed?.();
          }}
          onPause={() => setPlaying(false)}
          onEnded={() => setPlaying(false)}
          onTimeUpdate={(e) => {
            if (e.currentTarget.paused) {
              report(e.currentTarget.currentTime * 1000);
              draw();
            }
          }}
          onLoadedMetadata={(e) => {
            // a new file starts at normal speed unless the person chose another
            e.currentTarget.playbackRate = rate;
            draw();
          }}
          onError={onLoadError}
        />
      )}
    </div>
  );
}
