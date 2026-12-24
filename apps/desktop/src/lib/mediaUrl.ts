/** The URL of a file on Lake's own media server (Linux), each part of its path escaped. */
export function mediaUrl(base: string, path: string): string {
  return base + path.split("/").map(encodeURIComponent).join("/");
}
