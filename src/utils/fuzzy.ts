/**
 * Shared fuzzy-search helpers for client-side list filtering
 * (issue #17: 工具/项目数量多时的模糊搜索)。
 *
 * Matching contract — single source of truth for the Tools / Projects views:
 * - Case-insensitive: every comparison happens on lowercased code points.
 * - Subsequence match: every character of `query` must appear in `text` in
 *   order, gaps allowed — "nd" hits "node", "dn" does not.
 * - An empty `query` always matches, so an empty search box keeps the full
 *   list visible. Views trim the raw input before calling.
 *
 * Both functions are pure; the tool/project lists are small enough that no
 * memoization or debounce is needed.
 *
 * Test-style spec (no test framework in this repo — keep these as the
 * behavioral contract when touching the code):
 * - fuzzyMatch("", "node") === true        // 空 query 恒命中
 * - fuzzyMatch("nd", "node") === true      // 子序列允许跳字
 * - fuzzyMatch("od", "node") === true
 * - fuzzyMatch("dn", "node") === false     // 顺序必须一致
 * - fuzzyMatch("ND", "noDe") === true      // 大小写不敏感
 * - fuzzyMatch("xyz", "node") === false
 * - highlightMatches("node", "nd") →
 *   [{ text: "n", hit: true }, { text: "o", hit: false },
 *    { text: "d", hit: true }, { text: "e", hit: false }]
 * - highlightMatches("node", "") → [{ text: "node", hit: false }]
 * - highlightMatches("node", "xyz") → [{ text: "node", hit: false }]
 */

/** One rendered slice of a highlighted string. */
export interface FuzzyHighlightSegment {
  /** Verbatim slice of the original text (original casing preserved). */
  text: string;
  /** Whether this slice participates in the matched subsequence. */
  hit: boolean;
}

/**
 * Lowercases per code point so highlight indices stay aligned with the
 * original string even when a character expands while lowercasing.
 */
function lowercaseCodePoints(input: string): string[] {
  return [...input].map((char) => char.toLowerCase());
}

/**
 * Returns the matched code-point indices of `query` inside `text`, or null
 * when the query is not a subsequence. Empty query → [] (matches everything).
 */
function matchSubsequenceIndices(query: string, text: string): number[] | null {
  const needle = [...query].map((char) => char.toLowerCase());
  if (needle.length === 0) {
    return [];
  }
  const haystack = lowercaseCodePoints(text);
  const indices: number[] = [];
  let cursor = 0;
  for (const character of needle) {
    const found = haystack.indexOf(character, cursor);
    if (found === -1) {
      return null;
    }
    indices.push(found);
    cursor = found + 1;
  }
  return indices;
}

/**
 * Subsequence fuzzy match: every query character must appear in `text` in
 * order (gaps allowed), case-insensitive; empty query always hits.
 */
export function fuzzyMatch(query: string, text: string): boolean {
  return matchSubsequenceIndices(query, text) !== null;
}

/**
 * Splits `text` into render segments where characters participating in the
 * fuzzy match carry `hit: true` (callers tint them, e.g. with text-info).
 * Non-matching queries (including empty) return the whole text as one
 * unmatched segment so the value renders unchanged.
 */
export function highlightMatches(text: string, query: string): FuzzyHighlightSegment[] {
  const indices = matchSubsequenceIndices(query, text);
  if (indices === null || indices.length === 0) {
    return [{ text, hit: false }];
  }
  const hits = new Set(indices);
  const chars = [...text];
  const segments: FuzzyHighlightSegment[] = [];
  let start = 0;
  while (start < chars.length) {
    const hit = hits.has(start);
    let end = start + 1;
    while (end < chars.length && hits.has(end) === hit) {
      end += 1;
    }
    segments.push({ text: chars.slice(start, end).join(""), hit });
    start = end;
  }
  return segments;
}
