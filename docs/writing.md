# Writing Kiseki's documentation

This is the house style for everything under `docs/`, for `README.md`,
`fw/README.md` and `web/README.md`, and for the notes of a GitHub
release. The models are the classic system manuals, Apple's *Inside
Macintosh* above all: books that explain a system completely, in plain
sentences, to a reader who is assumed to be intelligent and new to it.

## The reader

Write for someone who has not followed the project. They have the manual
and the software, and nothing else: no issue tracker, no commit log, no
memory of how a feature came to be.

The user guide is for a person setting up and running a printer. It says
what to do, what will happen, and what to do when something else happens
instead. The developer guide is for a person about to change the code. It
says how the system is put together and why. The reference documents
(`protocol.md`, `motion.md`, `config.md` and the others at the top of
`docs/`) state the facts of one subject in full.

## What a document describes

A document describes the system as it is today.

**No history.** Issue numbers, slice and stage names, dates, review
rounds and "since" clauses belong to the tracker and the commit log. The
reader does not need to know that a feature arrived in three slices, only
what it does. Three places are exempt: `docs/decisions.md`, which records
decisions with their dates; a list of known problems, which may give
each problem's issue number; and release notes, which say what changed
since the last release, still without issue numbers or slice names.

**No test evidence.** How a feature was verified is the business of its
tests and its hardware-test issue. Do not write "component tests only" or
"driven on the simulator with fake bootloaders" in a manual.

**No maturity disclaimers.** Whether a feature has run on a real printer
is recorded in the tables of the status chapters and nowhere else. Do not
write "this has not yet been tested on a printer", how many printers use
Kiseki, or where the author's knowledge comes from. Where the reader has
to take care, say what to do: "Watch the first run of a new macro." That
Kiseki is an early project is said in the introductions, in those words,
as a **Notice**.
The "Status" section of `README.md`, the owner's own list of printers, is
exempt.

**No promises.** Describe unbuilt things only in a proposal or in the
status chapter's list of designs. Elsewhere, at most one sentence saying
that something is not available.

## Structure

Open each chapter with a paragraph that says what it covers and what the
reader should have read first. Then explain the ideas before the
procedures: a reader who knows what a *device* and a *bring-up* are can
follow the steps and recover when they fail.

Lead with the ordinary case. The exception, the refusal and the edge case
come afterwards, in a section of their own or in a table, and only the
ones a reader can actually meet.

Put each fact in one place and link to it from the others. The user guide
says how to use a thing, the developer guide how it works, and the
reference document gives the full detail. When the same paragraph appears
in two of them, one is wrong or soon will be.

Keep reference material uniform. Every command, config node and message
of one kind is described in the same order: what it is, its form, its
parameters, what it does, its errors.

## Sentences

Write complete sentences, in the present tense and the active voice.
Address the reader as "you" in the user guide.

Give each sentence one idea. A sentence that needs two semicolons, or a
parenthesis longer than a few words, is two or three sentences. A
parenthesis inside a parenthesis is a paragraph that has not been
written yet.

Define a term where it first appears, in italics, and then use that word
and no other for the thing. Kiseki's terms are in the glossary of
`docs/overview.md`; add to it when you introduce one.

Use short, ordinary words. Give exact numbers with their units, and name
the setting that changes them.

Name what the reader sees or types: the command, the config node, the
label on the button. Leave out what they do not: thread names, crate
names and wire endpoints have no place in the user guide.

Quote an error message when the reader will search for it. Otherwise say
what is refused and why.

Avoid the habits that mark text as machine-written: lists of three for
rhythm, a summary that repeats the section above it, "not X but Y"
constructions, a dash where a full stop would do, and words such as
"comprehensive", "robust", "seamless" or "leverage". Avoid this
project's own old habit as well, the chain of colons and clauses that
packs a whole design into one sentence.

## Format

* Markdown, wrapped at 76 columns. Headings in sentence case.
* Chapters of a guide are numbered files, with the number in the title.
  A long chapter is split into sub-pages, files numbered `03a-`, `03b-`
  with "3a." in the title; the chapter page lists them
  (`docs/tools/README.md`).
* Anything typed or printed is in a code block or code span. Buttons,
  tabs and panels are in bold, spelled as on the screen.
* Tables are for reference: things with the same few attributes. A cell
  holds a phrase or a sentence. If a cell needs a paragraph, the subject
  needs a section.
* Bold marks interface labels, the term in a definition list and,
  rarely, a warning. It is not for emphasis in running text.
* A **Warning** is for what can damage the printer or hurt someone. A
  **Note** is for what is easy to miss. A page full of them has none.
* State a hazard calmly, in proportion and once. Say what can happen,
  when, and what the reader does about it. Leave out capitals, "never" and
  "at once" where a plain instruction will do, and precautions larger than
  the risk: a reader who is alarmed for nothing stops reading warnings.
  This holds for what the programs print too.
* Diagrams are Mermaid, with the `host`, `device` and `wire` classes
  described in `docs/tools/README.md`.
* Code is cited as a path and the name of a function, type or constant,
  never a line number.
* Links between documents are relative. After renaming a chapter or a
  heading, run `node docs/tools/check-links.mjs`.

## Screenshots

Screenshots live in `docs/user/images/`, as PNG, and show the simulated
printer `configs/printers/ender3-skr-mini-test-fixture.kdl`.
`docs/tools/screenshots.sh` takes all of the web interface's again, and
`docs/tools/gui-screenshots.sh` those of the touchscreen interface
(`gui-*.png`, from saved state documents); run them when the interface
changes. Give every image alt text that says what it shows.

## The status chapters

Two chapters say what state Kiseki is in:
[Hardware status](user/14e-hardware-status.md) for users and
[Status](dev/12-status.md) for developers. They use four words:

| word | meaning |
|---|---|
| tested | has run on a real printer or board |
| built | implemented, and not yet tested on hardware |
| partly built | some of the design is implemented; the row says which part |
| designed | a proposal or an issue has the design; nothing is implemented |

Each feature has one row. When a feature's state changes, change its
row. Do not append an account of the work: that is the issue's job. The
results of a hardware test stay in its hwtest issue.
