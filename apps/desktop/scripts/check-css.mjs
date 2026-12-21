// A rule that is never closed swallows every rule after it: CSS nesting makes
// that valid, so nothing fails and half the app silently loses its styles.
// This stylesheet nests nothing but @media and @keyframes blocks, so any
// selector that opens inside another rule is a missing brace.
import { readFileSync } from "node:fs";

let failed = false;
for (const file of ["src/app.css", "src/tokens.css"]) {
  const text = readFileSync(new URL(`../${file}`, import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, (c) =>
    c.replace(/[^\n]/g, " "),
  );
  const open = []; // { line, at }: the blocks we are inside
  let line = 1;
  let start = 0;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === "\n") line++;
    if (ch === ";" || ch === "}") start = i + 1;
    if (ch === "{") {
      const head = text.slice(start, i).trim();
      const at = head.startsWith("@");
      const parent = open[open.length - 1];
      if (parent && !parent.at) {
        console.error(`${file}:${line}: "${head}" opens inside the rule that starts on line ${parent.line}: a } is missing`);
        failed = true;
      }
      open.push({ line, at });
      start = i + 1;
    } else if (ch === "}") {
      if (!open.pop()) {
        console.error(`${file}:${line}: a } closes nothing`);
        failed = true;
      }
    }
  }
  for (const b of open) {
    console.error(`${file}:${b.line}: this block is never closed`);
    failed = true;
  }
}
process.exit(failed ? 1 : 0);
