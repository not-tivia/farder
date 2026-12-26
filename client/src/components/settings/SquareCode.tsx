/** A QR code from Rust: one string of 0 and 1 per row. Always black on white with a white edge, in every theme: cameras need that. */
export default function SquareCode({ rows, label }: { rows: string[]; label: string }) {
  const n = rows.length + 8;
  let d = "";
  rows.forEach((r, y) => { for (let x = 0; x < r.length; x++) if (r[x] === "1") d += `M${x + 4} ${y + 4}h1v1h-1z`; });
  return (
    <svg width={200} height={200} viewBox={`0 0 ${n} ${n}`} shapeRendering="crispEdges" role="img" aria-label={label}>
      <rect width={n} height={n} fill="#fff" /><path d={d} fill="#000" />
    </svg>
  );
}
