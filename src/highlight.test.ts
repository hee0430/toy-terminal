import { describe, expect, it } from "vitest";
import { DEFAULT_HIGHLIGHT, findMatches, MAX_WORD_LENGTH, MAX_WORDS, sanitizeHighlight, type HighlightWord } from "./highlight";

const word = (text: string, caseSensitive = true): HighlightWord => ({ text, color: "#ffffff", bg: "#c62828", caseSensitive });

describe("findMatches", () => {
  it("대소문자 구분 여부에 따라 찾는다", () => {
    const text = "Error error ERROR";
    expect(findMatches(text, [word("ERROR")]).map((m) => m.start)).toEqual([12]);
    expect(findMatches(text, [word("error", false)]).map((m) => m.start)).toEqual([0, 6, 12]);
  });

  it("겹치면 앞에 있는 것, 같은 자리면 긴 단어가 이긴다", () => {
    const m = findMatches("FAILED", [word("FAIL"), word("FAILED"), word("ILE")]);
    expect(m.map((x) => x.word.text)).toEqual(["FAILED"]);
  });

  it("한 줄에서 찾는 개수에 상한이 있다", () => {
    expect(findMatches("E ".repeat(500), [word("E")]).length).toBeLessThanOrEqual(20);
  });
});

describe("sanitizeHighlight", () => {
  it("단어 목록이 없으면 기본 목록, 있으면 잘못된 항목만 버린다", () => {
    expect(sanitizeHighlight(undefined).words).toEqual(DEFAULT_HIGHLIGHT.words);
    const s = sanitizeHighlight({
      enabled: false,
      words: [{ text: "ok", color: "#abc", bg: "zzz" }, { text: "" }, { text: "x".repeat(MAX_WORD_LENGTH + 1) }, null, "str"],
    });
    expect(s.enabled).toBe(false);
    expect(s.words).toEqual([{ text: "ok", color: "#aabbcc", bg: "", caseSensitive: true }]);
  });

  it("단어 개수에 상한이 있다", () => {
    const words = Array.from({ length: MAX_WORDS + 10 }, (_, i) => ({ text: `w${i}`, color: "#fff" }));
    expect(sanitizeHighlight({ words }).words.length).toBe(MAX_WORDS);
  });
});
