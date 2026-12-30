import type { CardInfo } from "../lib/types";

/** Buttons that are part of the board, so they are not shown again below it. */
export const onBoard = (card: CardInfo, id: number) => (card.kind === "tictactoe" && id <= 9) || (card.kind === "four" && id <= 7);

/** The board of a game (docs/modules/games.md). Every mark is a letter and a colour, never a colour alone. */
export default function GameBoard({ card, busy, press }: { card: CardInfo; busy: boolean; press: (id: number) => void }) {
  const playing = card.status?.endsWith("is next") ?? false;
  if (card.kind === "tictactoe") {
    const squares = card.buttons.filter((b) => onBoard(card, b.id));
    if (!squares.length) return null;
    return (
      <div className="game-board three" role="group" aria-label="Board">
        {squares.map((b) => {
          const mark = b.label === "X" || b.label === "O" ? b.label : "";
          return <button key={b.id} type="button" className={`game-square ${mark}`} disabled={busy || !playing || !!mark} aria-label={`Square ${b.id}, ${mark || "empty"}`} onClick={() => press(b.id)}>{mark}</button>;
        })}
      </div>
    );
  }
  if (card.kind !== "four" || !card.text) return null;
  const rows = card.text.split("\n").map((r) => r.split(" "));
  return (
    <div className="game-board seven" role="group" aria-label="Board">
      {rows[0].map((_, c) => {
        const column = rows.map((r) => r[c]), filled = [...column].reverse().filter((m) => m !== "-");
        return (
          <button key={c} type="button" className="game-column" disabled={busy || !playing || column[0] !== "-"} onClick={() => press(c + 1)}
            aria-label={`Column ${c + 1}, ${filled.length ? `from below: ${filled.join(", ")}` : "empty"}`}>
            {column.map((m, r) => <span key={r} className={`game-disc ${m === "-" ? "" : m}`}>{m === "-" ? "" : m}</span>)}
          </button>
        );
      })}
    </div>
  );
}
