/*
 * lake-ffi: Lake's core for a host that is not Rust (the iOS app, apps/ios).
 * Every call takes a method name and its arguments as JSON and returns JSON:
 * {"ok": <result>} or {"error": "<what went wrong>"}. docs/FFI.md lists the
 * methods. Strings are UTF-8 and NUL-terminated.
 */
#ifndef LAKE_FFI_H
#define LAKE_FFI_H

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * The host's speech recogniser. `pcm` is `n` samples of mono 16 kHz audio,
 * valid only during the call. Returns a transcript as JSON,
 *   {"language": "en", "segments": [{"start_ms": 0, "end_ms": 900, "text": "...",
 *     "words": [{"start_ms": 0, "end_ms": 300, "text": "...", "confidence": 0.9}]}]}
 * in memory from malloc (Lake frees it with free), or NULL if it failed.
 * Called on the thread that called lake_call, before lake_call returns.
 */
typedef char *(*lake_transcribe_fn)(void *ctx, const float *pcm, size_t n);

/*
 * Runs one method. `transcribe` may be NULL for methods that transcribe
 * nothing. The answer is the caller's to release with lake_free. Never NULL.
 * May block for as long as the work takes: call it off the main thread.
 */
char *lake_call(const char *method, const char *args_json,
                lake_transcribe_fn transcribe, void *ctx);

/* Releases an answer of lake_call. NULL is allowed. */
void lake_free(char *answer);

#ifdef __cplusplus
}
#endif

#endif /* LAKE_FFI_H */
