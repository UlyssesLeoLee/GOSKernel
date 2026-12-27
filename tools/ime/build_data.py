#!/usr/bin/env python3
"""Build crates/gos-ime/data/{pinyin,cjk16}.bin from the upstream sources.

    build_data.py <pinyin_simp.dict.yaml> <unifont.bmp> <output dir>

Sources (Ubuntu packages `rime-data-pinyin-simp` and `unifont`):
  * rime-pinyin-simp, derived from the Android Pinyin IME, Apache-2.0
  * GNU Unifont glyphs, SIL OFL 1.1

pinyin.bin is the reading -> word graph in compressed adjacency form.  All
numbers are little-endian:

    u32 keys, u32 edges, u32 key_bytes, u32 chars
    u32 key_start[keys + 1]     into key text
    u32 edge_start[keys + 1]    into edges, heaviest first within a key
    u32 word[edges]             first char << 4 | length
    u16 weight[edges]           ln(1 + frequency) * 1000
    u8  key text                spelled without separators, keys sorted
    u16 chars                   UTF-16 (BMP only)

cjk16.bin is `u32 n, u16 codepoint[n] (sorted), u8 glyph[n][32]`, 16 rows of
two bytes, leftmost pixel in the top bit.
"""
import math
import struct
import sys

from PIL import Image

# Below this frequency only single characters are kept.
MIN_WORD_WEIGHT = 200
PUNCTUATION = [*range(0x3000, 0x3020), *range(0xFF01, 0xFF5F), *map(ord, "·—…‘’“”←↑→↓●○◆▲▼▶◀■□✓×")]


def entries(path):
    body = open(path, encoding="utf-8").read().split("\n...\n", 1)[1]
    for line in body.splitlines():
        parts = line.split("\t")
        if len(parts) != 3 or not all(0x3400 <= ord(c) <= 0x9FFF for c in parts[0]):
            continue
        word, reading, weight = parts[0], parts[1].replace(" ", ""), int(parts[2])
        if len(word) <= 15 and reading.isascii() and (len(word) == 1 or weight >= MIN_WORD_WEIGHT):
            yield reading, word, weight


def build_dictionary(path):
    graph = {}
    for reading, word, weight in entries(path):
        words = graph.setdefault(reading, {})
        words[word] = max(weight, words.get(word, 0))
    key_start, edge_start, words, weights, text, chars = [0], [0], [], [], b"", []
    for reading in sorted(graph):
        for word, weight in sorted(graph[reading].items(), key=lambda e: (-e[1], e[0])):
            words.append(len(chars) << 4 | len(word))
            weights.append(min(65535, round(math.log1p(weight) * 1000)))
            chars += map(ord, word)
        text += reading.encode()
        key_start.append(len(text))
        edge_start.append(len(words))
    out = struct.pack("<4I", len(graph), len(words), len(text), len(chars))
    for kind, values in (("I", key_start), ("I", edge_start), ("I", words), ("H", weights)):
        out += struct.pack(f"<{len(values)}{kind}", *values)
    return out + text + struct.pack(f"<{len(chars)}H", *chars), set(chars), len(graph), len(words)


def build_font(path, wanted):
    sheet = Image.open(path).convert("1")
    glyphs = {}
    for code in sorted(wanted):
        x, y = 32 + 16 * (code & 0xFF), 64 + 16 * (code >> 8)
        cell = sheet.crop((x, y, x + 16, y + 16))
        rows = [sum((cell.getpixel((i, r)) == 0) << (15 - i) for i in range(16)) for r in range(16)]
        glyphs[code] = struct.pack(">16H", *rows)
    out = struct.pack("<I", len(glyphs)) + struct.pack(f"<{len(glyphs)}H", *glyphs)
    return out + b"".join(glyphs.values())


def main():
    dictionary, sheet, out = sys.argv[1:]
    data, chars, keys, edges = build_dictionary(dictionary)
    gb2312 = {
        ord(bytes([hi, lo]).decode("gb2312"))
        for hi in range(0xB0, 0xF8)
        for lo in range(0xA1, 0xFF if hi != 0xD7 else 0xFA)
    }
    font = build_font(sheet, chars | gb2312 | set(PUNCTUATION))
    open(f"{out}/pinyin.bin", "wb").write(data)
    open(f"{out}/cjk16.bin", "wb").write(font)
    print(f"{keys} readings, {edges} candidate edges, {len(data)} bytes; font {len(font)} bytes")


main()
