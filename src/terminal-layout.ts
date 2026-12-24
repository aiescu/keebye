// Where the panes of the Factory go. Pure: numbers in, places out.

/** A pane's place in the grid, counted from 0. */
export interface Place { col: number; row: number; cols: number; rows: number }
export interface Grid { cols: number; rows: number; places: Place[] }
export type Direction = "left" | "right" | "up" | "down";

/** Most terminals that can be open at once. */
export const MOST = 9;
/** Below this width a second column would be too narrow to read. */
export const NARROW = 630;
/** How many panes can be asked for at once. All of them is the usual choice. */
const CHOICES = [1, 2, 3, 4, 6] as const;

const even = (cols: number, rows: number): Grid => ({
  cols, rows,
  places: Array.from({ length: cols * rows }, (_, i) => ({ col: i % cols, row: Math.floor(i / cols), cols: 1, rows: 1 })),
});

/** The smallest grid with room for `count` panes. */
export function gridFor(count: number): Grid {
  if (count <= 1) return even(1, 1);
  if (count === 2) return even(2, 1);
  // One tall and two stacked: three columns would leave about 50 characters each.
  if (count === 3) return { cols: 2, rows: 2, places: [
    { col: 0, row: 0, cols: 1, rows: 2 }, { col: 1, row: 0, cols: 1, rows: 1 }, { col: 1, row: 1, cols: 1, rows: 1 },
  ] };
  return count <= 4 ? even(2, 2) : count <= 6 ? even(3, 2) : even(3, 3);
}

/** What the list at the left takes of a window this wide: rows, a rail of marks, or nothing. As in terminals.css. */
export const besides = (width: number): number => width < 640 ? 0 : width < 900 ? 60 : Math.min(268, Math.max(232, width * .21));

/** Most panes that stay readable in this much room. */
export function roomFor(width: number, height: number): number {
  const cols = width < NARROW ? 1 : width < 1000 ? 2 : 3;
  const rows = height < 380 ? 1 : height < 560 ? 2 : 3;
  return cols === 1 ? 1 : rows === 1 ? 2 : cols === 2 ? 4 : rows * 3;
}

/** The panes on screen when `shown` fit at once: the page that holds the one with the keyboard. */
export function visibleRange(count: number, shown: number, focused: number): [start: number, end: number] {
  if (shown >= count) return [0, count];
  const start = Math.floor(Math.max(0, focused) / shown) * shown;
  // The last page is filled up with the panes before it, so no half of the window stays empty.
  const first = Math.min(start, count - shown);
  return [first, first + shown];
}

/** The layouts that would change something with `count` panes open. */
export const layoutChoices = (count: number): number[] => CHOICES.filter(n => n < count);

/** The pane next to `from` in a direction, or `from` itself at the edge. */
export function neighbour(places: Place[], from: number, direction: Direction): number {
  const here = places[from];
  if (!here) return from;
  const sideways = direction === "left" || direction === "right";
  const across = (p: Place) => sideways ? [p.row, p.row + p.rows] : [p.col, p.col + p.cols];
  const gap = (p: Place) => direction === "right" ? p.col - here.col - here.cols
    : direction === "left" ? here.col - p.col - p.cols
    : direction === "down" ? p.row - here.row - here.rows
    : here.row - p.row - p.rows;
  const [start, end] = across(here);
  let best = from, nearest = Infinity;
  places.forEach((place, i) => {
    const [a, b] = across(place);
    if (i === from || b <= start || a >= end || gap(place) < 0 || gap(place) >= nearest) return;
    best = i;
    nearest = gap(place);
  });
  return best;
}
