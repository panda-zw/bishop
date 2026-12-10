/// Terminal color codes (ANSI escape sequences) in log output.
///
/// Apps such as NestJS color their logs. Shown as text, the codes read as
/// `⌧[32m` noise; here they become colored segments, and every other escape
/// sequence (cursor moves, line clears, window titles) is dropped.

export interface Segment {
  text: string;
  /// A CSS class for the 16 standard colors (themed in app.css)...
  cls?: string;
  /// ...or an exact color for 256-color and true-color codes.
  color?: string;
  bold?: boolean;
  dim?: boolean;
}

// CSI sequences (ESC [ ... final byte), OSC sequences (ESC ] ... BEL or ESC \),
// and any other two-byte ESC sequence.
const ESCAPES = /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]/g;
const SGR = /\x1b\[([0-9;]*)m/g;

/// The text with every escape sequence removed.
export function stripAnsi(s: string): string {
  return s.includes("\x1b") ? s.replace(ESCAPES, "") : s;
}

/// xterm's 256-color palette, entries 16-255 (the first 16 use the classes).
function color256(n: number): string {
  if (n >= 232) {
    const v = 8 + (n - 232) * 10;
    return `rgb(${v},${v},${v})`;
  }
  const i = n - 16;
  const step = (x: number) => (x === 0 ? 0 : 55 + x * 40);
  return `rgb(${step(Math.floor(i / 36))},${step(Math.floor(i / 6) % 6)},${step(i % 6)})`;
}

/// Split a line into colored segments. A line without escape codes comes back
/// as one plain segment, cheaply.
export function parseAnsi(line: string): Segment[] {
  if (!line.includes("\x1b")) return [{ text: line }];
  const out: Segment[] = [];
  let cur: Omit<Segment, "text"> = {};
  let last = 0;
  const push = (raw: string) => {
    const text = stripAnsi(raw);
    if (text) out.push({ text, ...cur });
  };
  for (const m of line.matchAll(SGR)) {
    push(line.slice(last, m.index));
    last = m.index! + m[0].length;
    const codes = m[1] === "" ? [0] : m[1].split(";").map(Number);
    for (let i = 0; i < codes.length; i++) {
      const c = codes[i];
      if (c === 0) cur = {};
      else if (c === 1) cur = { ...cur, bold: true };
      else if (c === 2) cur = { ...cur, dim: true };
      else if (c === 22) cur = { ...cur, bold: false, dim: false };
      else if (c === 39) cur = { ...cur, cls: undefined, color: undefined };
      else if (c >= 30 && c <= 37) cur = { ...cur, cls: `ansi-${c - 30}`, color: undefined };
      else if (c >= 90 && c <= 97) cur = { ...cur, cls: `ansi-${c - 90}`, color: undefined };
      else if (c === 38 && codes[i + 1] === 5) {
        const n = codes[i + 2] ?? 0;
        cur = n < 16
          ? { ...cur, cls: `ansi-${n % 8}`, color: undefined }
          : { ...cur, cls: undefined, color: color256(n) };
        i += 2;
      } else if (c === 38 && codes[i + 1] === 2) {
        const [r, g, b] = [codes[i + 2] ?? 0, codes[i + 3] ?? 0, codes[i + 4] ?? 0];
        cur = { ...cur, cls: undefined, color: `rgb(${r},${g},${b})` };
        i += 4;
      } else if (c === 48 && (codes[i + 1] === 5 || codes[i + 1] === 2)) {
        i += codes[i + 1] === 5 ? 2 : 4; // backgrounds: ignored, they fight the theme
      }
    }
  }
  push(line.slice(last));
  return out;
}
