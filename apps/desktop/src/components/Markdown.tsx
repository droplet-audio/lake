import { blocks, type Span } from "../lib/markdown";

function Spans({ spans }: { spans: Span[] }) {
  return (
    <>
      {spans.map((s, i) => (s.style === "bold" ? <strong key={i}>{s.text}</strong> : s.style === "italic" ? <em key={i}>{s.text}</em> : s.style === "code" ? <code key={i}>{s.text}</code> : s.text))}
    </>
  );
}

/** A text a model wrote, shown as the Markdown it is. Nothing in it can be clicked. */
export function Markdown({ text }: { text: string }) {
  return (
    <div className="markdown">
      {blocks(text).map((b, i) => {
        if (b.kind === "heading") {
          const Tag = (["h3", "h4", "h5"] as const)[b.level - 1];
          return (
            <Tag key={i}>
              <Spans spans={b.spans} />
            </Tag>
          );
        }
        if (b.kind === "list") {
          const Tag = b.ordered ? "ol" : "ul";
          return (
            <Tag key={i}>
              {b.items.map((item, n) => (
                <li key={n}>
                  <Spans spans={item} />
                </li>
              ))}
            </Tag>
          );
        }
        if (b.kind === "table") {
          return (
            <div className="markdown__table" key={i}>
              <table>
                <thead>
                  <tr>
                    {b.head.map((cell, n) => (
                      <th key={n}>
                        <Spans spans={cell} />
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {b.rows.map((row, r) => (
                    <tr key={r}>
                      {row.map((cell, n) => (
                        <td key={n}>
                          <Spans spans={cell} />
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          );
        }
        return (
          <p key={i}>
            <Spans spans={b.spans} />
          </p>
        );
      })}
    </div>
  );
}
