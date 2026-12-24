/**
 * A recording the webview's player could not load from its address, fetched by the page
 * and handed to the player from memory.
 *
 * On Linux the webview (WebKitGTK before 2.54) gives media to GStreamer, which cannot read
 * the asset protocol, so every `<audio>` pointed at it ends in an error
 * (https://bugs.webkit.org/show_bug.cgi?id=146351). The page itself can fetch the same
 * address, and the player can play and seek what the page holds.
 *
 * Returns an address for the player; the caller gives it back with `URL.revokeObjectURL`.
 * Rejects when the file cannot be fetched (missing, or outside what the window may read).
 */
export async function holdInMemory(src: string, get: typeof fetch = fetch): Promise<string> {
  const res = await get(src);
  if (!res.ok) throw new Error(`audio not fetched: ${res.status}`);
  return URL.createObjectURL(await res.blob());
}
