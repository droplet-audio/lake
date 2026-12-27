/**
 * The 24 recovery words as they are written on paper: down the columns, six
 * to a column, each with its number.
 */
export function RecoveryWords({ words, label }: { words: string[]; label: string }) {
  const rows = [0, 1, 2, 3, 4, 5];
  const columns = [0, 1, 2, 3];
  return (
    <ol className="protect__words mono" aria-label={label}>
      {rows.flatMap((row) =>
        columns.map((column) => {
          const n = row + column * 6;
          return (
            <li key={n} value={n + 1} style={{ gridRow: row + 1, gridColumn: column + 1 }}>
              <span className="protect__n">{n + 1}</span> {words[n]}
            </li>
          );
        }),
      )}
    </ol>
  );
}
