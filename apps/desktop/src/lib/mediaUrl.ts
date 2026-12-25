/** The URL of a file on Lake's own media server (Linux), each part of its path escaped. */
export function mediaUrl(base: string, path: string): string {
  return base + path.split("/").map(encodeURIComponent).join("/");
}

/** The URL of a protected library's recording on that server, which sends it from Lake's memory by the memory's id. */
export function memoryUrl(base: string, id: string): string {
  return `${base}.memory/${encodeURIComponent(id)}`;
}
