#!/usr/bin/env node
// Build zim's bundled pinyin dictionary.
//
// Sources (fetch separately into a source dir, not committed):
//   pinyin.txt       https://github.com/mozillazg/pinyin-data          (MIT)
//   phrases.txt      https://github.com/mozillazg/phrase-pinyin-data   (MIT)
//   jieba_dict.txt   https://github.com/fxsjy/jieba/blob/master/jieba/dict.txt (MIT)
//   subtlex_wf.tsv   SUBTLEX-CH word frequencies, UTF-8 converted from
//                    https://www.ugent.be/pp/experimentele-psychologie/en/research/documents/subtlexch
//                    (GB18030 `SUBTLEX-CH-WF`, columns: Word WCount ...)
//
// Usage: node scripts/build-dict.mjs <source-dir> <output.tsv>

import fs from 'node:fs';
import path from 'node:path';

const [srcDir, outFile] = process.argv.slice(2);
if (!srcDir || !outFile) {
  console.error('usage: node scripts/build-dict.mjs <source-dir> <output.tsv>');
  process.exit(1);
}

const TONE_MAP = {
  'ā': 'a', 'á': 'a', 'ǎ': 'a', 'à': 'a',
  'ē': 'e', 'é': 'e', 'ě': 'e', 'è': 'e',
  'ī': 'i', 'í': 'i', 'ǐ': 'i', 'ì': 'i',
  'ō': 'o', 'ó': 'o', 'ǒ': 'o', 'ò': 'o',
  'ū': 'u', 'ú': 'u', 'ǔ': 'u', 'ù': 'u',
  'ǖ': 'v', 'ǘ': 'v', 'ǚ': 'v', 'ǜ': 'v', 'ü': 'v',
  'ń': 'n', 'ň': 'n', 'ǹ': 'n',
  'ḿ': 'm',
};

function normalizePinyin(text) {
  let out = '';
  for (const ch of text.trim().toLowerCase()) {
    if (TONE_MAP[ch]) out += TONE_MAP[ch];
    else if (/[a-z]/.test(ch)) out += ch;
  }
  return out;
}

const isHan = (s) => /^[\u3400-\u4dbf\u4e00-\u9fff]+$/.test(s);

// Word -> frequency from jieba.
const jiebaFreq = new Map();
for (const line of fs.readFileSync(path.join(srcDir, 'jieba_dict.txt'), 'utf8').split(/\r?\n/)) {
  const m = /^(\S+)\s+(\d+)\s+\S+/.exec(line);
  if (!m) continue;
  jiebaFreq.set(m[1], Math.max(jiebaFreq.get(m[1]) ?? 0, Number(m[2])));
}

// Daily conversational word frequencies from SUBTLEX-CH (film subtitles).
const subtlex = new Map();
const subtlexPath = path.join(srcDir, 'subtlex_wf.tsv');
if (fs.existsSync(subtlexPath)) {
  for (const line of fs.readFileSync(subtlexPath, 'utf8').split(/\r?\n/)) {
    const cols = line.split('\t');
    if (cols.length < 2) continue;
    const word = cols[0].trim();
    const count = Number(cols[1]);
    if (!word || !Number.isFinite(count) || !isHan(word)) continue;
    subtlex.set(word, Math.max(subtlex.get(word) ?? 0, Math.round(count)));
  }
} else {
  console.warn(`warning: ${subtlexPath} not found; falling back to jieba frequencies only`);
}

// Single character readings from pinyin-data (keep all readings).
const charReadings = new Map();
for (const line of fs.readFileSync(path.join(srcDir, 'pinyin.txt'), 'utf8').split(/\r?\n/)) {
  const m = /^U\+([0-9A-Fa-f]+):\s*(.+?)\s*(?:#.*)?$/.exec(line);
  if (!m) continue;
  const ch = String.fromCodePoint(parseInt(m[1], 16));
  if (!isHan(ch)) continue;
  const readings = [...new Set(m[2].split(',').map((p) => normalizePinyin(p)).filter((p) => /^[a-z]+$/.test(p)))];
  if (readings.length) charReadings.set(ch, readings);
}

const charFreq = (ch) => Math.max(subtlex.get(ch) ?? 0, jiebaFreq.get(ch) ?? 0);
const wordFreq = (word) => {
  const s = subtlex.get(word) ?? 0;
  // Mix in jieba frequencies for words that subtitles under-represent
  // (place names, written expressions), without drowning subtitle counts.
  const j = Math.round((jiebaFreq.get(word) ?? 0) * 0.35);
  return Math.max(1, s, j);
};

// Entries keyed by `word\tpinyin` so polyphonic single characters keep every reading.
const entries = new Map();
const knownWords = new Set();
const wordKey = new Map();
const addEntry = (word, syllables, weight) => {
  if (!syllables.length || syllables.length !== [...word].length) return false;
  if (syllables.some((s) => !/^[a-z]+$/.test(s))) return false;
  const key = `${word}\t${syllables.join(' ')}`;
  entries.set(key, { word, syllables, weight: Math.max(1, weight) });
  knownWords.add(word);
  wordKey.set(word, key);
  return true;
};

// 1. Single characters: every reading with the character's frequency.
// The first reading gets the full frequency; additional (often rare) readings
// are down-weighted so e.g. 干's rare "àn" reading does not outrank 安.
for (const [ch, readings] of charReadings) {
  const weight = charFreq(ch);
  if (weight < 10) continue;
  readings.forEach((reading, index) => {
    const readingWeight = index === 0 ? weight : Math.max(1, Math.round(weight * 0.05));
    addEntry(ch, [reading], readingWeight);
  });
}

// 2. Authoritative phrase pinyin from phrase-pinyin-data.
let phrases = 0;
for (const line of fs.readFileSync(path.join(srcDir, 'phrases.txt'), 'utf8').split(/\r?\n/)) {
  const colon = line.indexOf(':');
  if (colon <= 0) continue;
  const word = line.slice(0, colon).trim();
  if (!word || !isHan(word) || word.length > 4) continue;
  const syllables = line
    .slice(colon + 1)
    .replace(/#.*$/, '')
    .trim()
    .split(/\s+/)
    .map((p) => normalizePinyin(p))
    .filter(Boolean);
  if (addEntry(word, syllables, wordFreq(word))) phrases++;
}

// Pinyin for words missing from phrase-pinyin-data is derived from the first
// reading of each character. Polyphonic characters are still used (their first
// reading is the common one far more often than not), but such words are
// down-weighted to limit the impact of occasional wrong readings.
const derivedPinyin = (word) => {
  const syllables = [];
  let ambiguous = false;
  for (const ch of word) {
    const readings = charReadings.get(ch);
    if (!readings || !readings.length) return null;
    if (readings.length > 1) ambiguous = true;
    syllables.push(readings[0]);
  }
  return { syllables, penalty: ambiguous ? 0.25 : 1 };
};

// 3. SUBTLEX-CH words missing from phrase-pinyin-data.
let subtlexDerived = 0;
for (const [word, weight] of subtlex) {
  if (word.length < 2 || word.length > 4 || weight < 2) continue;
  if (knownWords.has(word)) continue;
  const derived = derivedPinyin(word);
  if (!derived) continue;
  const adjusted = Math.max(1, Math.round(weight * derived.penalty));
  if (addEntry(word, derived.syllables, adjusted)) subtlexDerived++;
}

// 4. Jieba words missing from both: lower weight.
let jiebaDerived = 0;
for (const [word, freq] of jiebaFreq) {
  if (!isHan(word) || word.length < 2 || word.length > 4 || freq < 15) continue;
  if (knownWords.has(word)) continue;
  const derived = derivedPinyin(word);
  if (!derived) continue;
  const adjusted = Math.max(1, Math.round(freq * 0.2 * derived.penalty));
  if (addEntry(word, derived.syllables, adjusted)) jiebaDerived++;
}

// 5. Everyday conversational compounds that word-segmented dictionaries
// (jieba / SUBTLEX) split into single characters, e.g. 这是、我就、好的.
// Their weight is derived from the frequency of their characters.
const SUPPLEMENTARY_PHRASES = [
  '这是', '那是', '我就', '你没', '他说', '她说', '我说', '你是', '我是', '他是', '她是',
  '你还', '我也', '你也', '他还', '她还', '我有', '你有', '他有', '我没', '他没',
  '我要', '你要', '他要', '我想', '你想', '他想', '我会', '你会', '他会', '我能', '你能', '他能',
  '我在', '你在', '他在', '她在', '还有', '就是', '好的', '是的', '对啊', '好吧', '行吧', '行吗',
  '是吗', '对吗', '这次', '那次', '这边', '那边', '这下', '那下', '干嘛',
  '西安',
];
let supplemented = 0;
for (const word of SUPPLEMENTARY_PHRASES) {
  const derived = derivedPinyin(word);
  if (!derived) continue;
  let geom = 1;
  let ok = true;
  for (const ch of word) {
    const f = charFreq(ch);
    if (f <= 0) {
      ok = false;
      break;
    }
    geom *= f;
  }
  if (!ok) continue;
  const pseudo = Math.max(2, Math.round(Math.pow(geom, 1 / word.length) * 0.02));
  const existingKey = wordKey.get(word);
  if (existingKey) {
    const existing = entries.get(existingKey);
    if (existing && existing.weight < pseudo) existing.weight = pseudo;
  } else if (addEntry(word, derived.syllables, pseudo)) {
    supplemented++;
  }
}

// Keep rows sorted by weight for faster early exits in the engine.
const rows = [...entries.values()].sort((a, b) => b.weight - a.weight);
const out = [];
out.push('# zim bundled pinyin dictionary');
out.push('# word\tpinyin syllables\tweight');
for (const r of rows) out.push(`${r.word}\t${r.syllables.join(' ')}\t${r.weight}`);
fs.mkdirSync(path.dirname(outFile), { recursive: true });
fs.writeFileSync(outFile, out.join('\n') + '\n', 'utf8');

const phrasesTotal = rows.filter((r) => r.syllables.length > 1).length;
console.log(
  `entries=${rows.length} phrases=${phrasesTotal} phrase-data=${phrases} subtlex-derived=${subtlexDerived} jieba-derived=${jiebaDerived} supplemented=${supplemented} subtlex=${subtlex.size}`,
);
console.log(
  `top: ${rows.slice(0, 8).map((r) => `${r.word}(${r.weight})`).join('  ')}`,
);
