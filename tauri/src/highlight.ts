import type { IBufferLine, IDecoration, Terminal } from "@xterm/xterm";
import { normalizeHex } from "./colors";

/** 강조할 단어. 색은 "#rrggbb"이고 빈 문자열이면 칠하지 않는다. */
export type HighlightWord = { text: string; color: string; bg: string; caseSensitive: boolean };
export type HighlightSettings = { enabled: boolean; words: HighlightWord[] };

export const MAX_WORDS = 50;
export const MAX_WORD_LENGTH = 100;
const MAX_PER_LINE = 20;
/** 한 번에 칠하는 개수와 훑는 줄 수의 상한. 큰 출력이 쏟아져도 화면이 멈추지 않게 한다. */
const MAX_PER_PASS = 500;
const MAX_LINES_PER_PASS = 1000;

/** 어두운 배경과 밝은 배경 모두에서 보이도록 색 배경 + 흰 글자로 둔다. */
export const DEFAULT_HIGHLIGHT: HighlightSettings = {
  enabled: true,
  words: [
    { text: "ERROR", color: "#ffffff", bg: "#c62828", caseSensitive: true },
    { text: "FAIL", color: "#ffffff", bg: "#c62828", caseSensitive: true },
    { text: "WARN", color: "#ffffff", bg: "#b26a00", caseSensitive: true },
    { text: "SUCCESS", color: "#ffffff", bg: "#2e7d32", caseSensitive: true },
  ],
};

/** 파일에서 읽은 값을 믿지 않고 항목별로 검사한다. 단어 목록이 없으면 기본 목록. */
export function sanitizeHighlight(raw: unknown): HighlightSettings {
  const r = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const out: HighlightSettings = { enabled: r.enabled !== false, words: DEFAULT_HIGHLIGHT.words.map((w) => ({ ...w })) };
  if (!Array.isArray(r.words)) return out;
  out.words = [];
  for (const w of r.words) {
    if (out.words.length >= MAX_WORDS) break;
    if (!w || typeof w !== "object") continue;
    const text = typeof w.text === "string" ? w.text : "";
    if (!text || text.length > MAX_WORD_LENGTH) continue;
    const color = typeof w.color === "string" ? (normalizeHex(w.color) ?? "") : "";
    const bg = typeof w.bg === "string" ? (normalizeHex(w.bg) ?? "") : "";
    out.words.push({ text, color: color || bg ? color : "#ffffff", bg, caseSensitive: w.caseSensitive !== false });
  }
  return out;
}

export type Match = { start: number; length: number; word: HighlightWord };

/** 한 줄에서 단어가 나온 곳을 찾는다. 겹치면 앞에 있는 것, 같은 자리면 더 긴 것이 이긴다. */
export function findMatches(text: string, words: HighlightWord[]): Match[] {
  const lower = text.toLowerCase();
  const canFold = lower.length === text.length; // 소문자로 바꾸면 길이가 달라지는 글자가 있으면 대소문자 무시 단어는 건너뛴다
  const found: Match[] = [];
  for (const word of words) {
    if (!word.text || (!word.caseSensitive && !canFold)) continue;
    const hay = word.caseSensitive ? text : lower;
    const needle = word.caseSensitive ? word.text : word.text.toLowerCase();
    for (let i = hay.indexOf(needle); i >= 0 && found.length < MAX_PER_LINE * 4; i = hay.indexOf(needle, i + needle.length)) {
      found.push({ start: i, length: needle.length, word });
    }
  }
  found.sort((a, b) => a.start - b.start || b.length - a.length);
  const out: Match[] = [];
  let end = 0;
  for (const m of found) {
    if (m.start < end) continue;
    out.push(m);
    end = m.start + m.length;
    if (out.length >= MAX_PER_LINE) break;
  }
  return out;
}

/** 줄의 글자와, 글자마다 시작 칸·끝 칸(미포함). 한글 같은 두 칸 글자 때문에 글자 번호와 칸 번호가 다를 수 있다. */
function lineText(line: IBufferLine): { text: string; cols: number[]; ends: number[] } {
  let text = "";
  const cols: number[] = [];
  const ends: number[] = [];
  for (let x = 0; x < line.length; x++) {
    const cell = line.getCell(x);
    if (!cell || cell.getWidth() === 0) continue; // 두 칸 글자의 뒤쪽 칸
    const chars = cell.getChars() || " ";
    for (let k = 0; k < chars.length; k++) {
      cols.push(x);
      ends.push(x + cell.getWidth());
    }
    text += chars;
  }
  const n = text.trimEnd().length; // 줄 끝의 빈 칸은 찾을 필요가 없다
  cols.length = n;
  ends.length = n;
  return { text: text.slice(0, n), cols, ends };
}

/**
 * 터미널에 새로 쓰인 줄에서 단어를 찾아 색을 입힌다. 설정은 훑을 때마다 읽으므로 바뀌면 그 뒤 출력부터 적용된다.
 * 줄바꿈으로 접힌 줄은 칸 줄마다 따로 보므로 접힌 경계에 걸친 단어는 놓친다.
 */
export function attachHighlighter(term: Terminal, getSettings: () => HighlightSettings): () => void {
  let from = term.registerMarker(0); // 아직 줄이 끝나지 않았을 수 있어 다음에 다시 보는 줄
  let open: IDecoration[] = [];
  let frame = 0;

  const clearOpen = () => {
    for (const d of open) {
      d.marker.dispose();
      d.dispose();
    }
    open = [];
  };

  const scan = () => {
    frame = 0;
    const buf = term.buffer.active;
    if (buf.type !== "normal") return; // vim, less 같은 전체 화면 프로그램은 건너뛴다
    const cfg = getSettings();
    const cursorAbs = buf.baseY + buf.cursorY;
    let start = from.line < 0 ? cursorAbs : from.line; // 줄이 스크롤백에서 밀려났으면 지금 줄부터
    start = Math.max(start, cursorAbs - MAX_LINES_PER_PASS);
    clearOpen();
    let budget = MAX_PER_PASS;
    if (cfg.enabled && cfg.words.length) {
      for (let y = start; y <= cursorAbs && budget > 0; y++) {
        const line = buf.getLine(y);
        if (!line) continue;
        const { text, cols, ends } = lineText(line);
        for (const m of findMatches(text, cfg.words)) {
          if (budget-- <= 0) break;
          const marker = term.registerMarker(y - cursorAbs);
          const x = cols[m.start];
          const deco = term.registerDecoration({
            marker,
            x,
            width: ends[m.start + m.length - 1] - x,
            foregroundColor: m.word.color || undefined,
            backgroundColor: m.word.bg || undefined,
          });
          if (!deco) {
            marker.dispose();
            continue;
          }
          if (y === cursorAbs) open.push(deco); // 다음에 이 줄을 다시 칠할 때 먼저 지운다
        }
      }
    }
    from.dispose();
    from = term.registerMarker(0);
  };

  const sub = term.onWriteParsed(() => {
    if (!frame) frame = requestAnimationFrame(scan);
  });
  return () => {
    sub.dispose();
    cancelAnimationFrame(frame);
    clearOpen();
    from.dispose();
  };
}
