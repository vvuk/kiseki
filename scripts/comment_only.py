# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Whether two versions of a file differ in comments only (landing_gate.py).

`same_code(path, old, new)` compares the texts with the comments taken out
and runs of whitespace between tokens counted as one space. It knows
`.rs`, `.kdl`, `.slint` (one scanner) and `.toml` (parsed); for any other
file, and for a text it cannot scan, the answer is no.

A doc comment counts as present or absent: rewording one is a comment
change, adding or removing one is not (`missing_docs` and clippy see it).
Its text can still reach a program (`--help` from clap, a schema), which is
why the gate runs the everyday tests on such a change all the same.
"""

import re
import tomllib

# A raw string: Rust's r"", r#""#, br#""#; KDL's #""# as well.
_RAW = {
    ".rs": re.compile(r'(?:b|c)?r(#*)"'),
    ".kdl": re.compile(r'r?(#+)"(?:"")?|r()"'),
    ".slint": None,
}
_CHAR = re.compile(r"'(?:\\(?:u\{[0-9a-fA-F_]*\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'")
_WORD = re.compile(r"\w+")
_OUTER = re.compile(r"///(?!/)|/\*\*(?![*/])")
_INNER = re.compile(r"//!|/\*!")
# What stands for a run of whitespace, of ended lines (KDL), of doc comments.
_GAPS = (" ", "\n", "<outer doc>", "<inner doc>")


class Unscannable(ValueError):
    """The text ends inside a string or a comment, or has a form not known."""


def _end(text, what, start):
    i = text.find(what, start)
    if i < 0:
        raise Unscannable(what)
    return i + len(what)


def _comment_end(text, i):
    if text.startswith("//", i):
        n = text.find("\n", i)
        return len(text) if n < 0 else n
    depth, i = 1, i + 2
    while depth:
        close = text.find("*/", i)
        if close < 0:
            raise Unscannable("*/")
        opened = text.find("/*", i, close)
        if opened >= 0:
            depth, i = depth + 1, opened + 2
        else:
            depth, i = depth - 1, close + 2
    return i


def _string_end(text, i, kind):
    if kind == ".kdl" and text.startswith('"""', i):
        quote, i = '"""', i + 3
    else:
        quote, i = '"', i + 1
    while not text.startswith(quote, i):
        if i >= len(text):
            raise Unscannable(quote)
        i += 2 if text[i] == "\\" else 1
    return i + len(quote)


# Ends of lines besides \n and \r\n: the formats disagree on which they know.
_ODD_LINE_END = re.compile("\r(?!\n)|[\v\f\x85\u2028\u2029]")


def code_of(kind, text):
    """The text's tokens without comments: strings whole, one space for any
    run of whitespace and comments, one mark for a run of doc comments of a
    kind. In KDL a newline ends a node, so it is not a space there."""
    if kind == ".slint" and "\\{" in text:
        raise Unscannable("a string with an expression in it")
    if kind in (".kdl", ".slint") and _ODD_LINE_END.search(text):
        raise Unscannable("an unusual end of line")
    out, i, n = [], 0, len(text)

    def gap(mark):
        # The strongest of neighbouring gaps stays: doc, newline, space.
        while out and out[-1] in _GAPS[:2] and _GAPS.index(mark) > _GAPS.index(out[-1]):
            out.pop()
        if not (out and out[-1] in _GAPS and (mark in _GAPS[:2] or out[-1] == mark)):
            out.append(mark)

    while i < n:
        c = text[i]
        if c.isspace():
            gap("\n" if kind == ".kdl" and c in "\r\n" else " ")
            i += 1
        elif text.startswith(("//", "/*"), i):
            outer, inner = (kind == ".rs" and r.match(text, i) for r in (_OUTER, _INNER))
            gap("<outer doc>" if outer else "<inner doc>" if inner else " ")
            i = _comment_end(text, i)
        elif kind == ".kdl" and c == "\\":
            # It takes the next newline, but not the one after a comment line.
            raise Unscannable("a line continuation")
        else:
            raw = _RAW[kind].match(text, i) if _RAW[kind] else None
            if raw:
                hashes = raw.group(1) or ""
                quotes = '"""' if raw.group(0).endswith('"""') else '"'
                e = _end(text, quotes + hashes, raw.end())
            elif c == '"':
                e = _string_end(text, i, kind)
            elif kind == ".rs" and (char := _CHAR.match(text, i)):
                e = char.end()
            elif word := _WORD.match(text, i):
                # Whole words, so that the r of `for"` starts no raw string.
                e = word.end()
            else:
                e = i + 1
            out.append(text[i:e])
            i = e
    while out and out[-1] in _GAPS[:2]:
        out.pop()
    return out[1:] if out and out[0] in _GAPS[:2] else out


def same_code(path, old, new):
    kind = "." + path.rsplit(".", 1)[-1]
    try:
        if kind == ".toml":
            # As text: to Python true equals 1 equals 1.0.
            return repr(tomllib.loads(old)) == repr(tomllib.loads(new))
        if kind not in _RAW:
            return False
        return code_of(kind, old) == code_of(kind, new)
    except (Unscannable, tomllib.TOMLDecodeError):
        return False
