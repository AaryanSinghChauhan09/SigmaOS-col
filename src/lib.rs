//! col — filter reverse line feeds from input (util-linux col(1) semantics).
//!
//! Faithful port of the util-linux `col` algorithm: input is modelled as
//! characters placed on half-line-spaced rows at byte columns; control
//! characters move the cursor or switch charset; at flush time each row is
//! rendered with minimal backspace/space/tab sequences.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::collections::VecDeque;
use std::io::{self, Read, Write};

const SPACE: char = ' ';
const BS: char = '\u{8}';
const NL: char = '\n';
const CR: char = '\r';
const TAB: char = '\t';
const VT: char = '\u{b}';
const ESC: char = '\u{1b}';
const RLF: char = '\u{7}'; // BEL — ESC-007 reverse line feed
const RHLF: char = '\u{8}'; // BS  — ESC-010 reverse half-line feed
const FHLF: char = '\u{9}'; // TAB — ESC-011 forward half-line feed
const SO: char = '\u{e}'; // activate G1 charset
const SI: char = '\u{f}'; // activate G0 charset

const BUFFER_MARGIN: usize = 32;

/// Character-set state (G0/G1), mirrors upstream `enum`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    /// Normal (G0).
    Normal,
    /// Alternate (G1).
    Alternate,
}

/// One stored character on a row.
#[derive(Clone)]
struct ColChar {
    column: usize,
    ch: char,
    width: isize,
    set: Charset,
}

/// One half-line row of characters.
#[derive(Default)]
struct ColLine {
    chars: Vec<ColChar>,
    needs_sort: bool,
}

/// Runtime options mirroring `struct col_ctl`.
#[derive(Clone, Copy)]
pub struct ColOpts {
    /// `-b`: do not output backspaces (print only last char per column).
    pub no_backspaces: bool,
    /// `-f`: permit forward half line feeds.
    pub fine: bool,
    /// `-p`: pass unknown control sequences through.
    pub pass_unknown: bool,
    /// `-h`: convert spaces to tabs (this is the upstream default).
    pub compress_spaces: bool,
    /// `-l NUM`: buffered line count (accepted; buffering is unbounded here).
    pub max_bufd_lines: usize,
}

impl Default for ColOpts {
    fn default() -> Self {
        Self {
            no_backspaces: false,
            fine: false,
            pass_unknown: false,
            compress_spaces: true,
            max_bufd_lines: BUFFER_MARGIN * 2,
        }
    }
}

/// Mutable cursor/line state, mirrors `struct col_lines` + parts of `col_ctl`.
struct State {
    lines: VecDeque<ColLine>,
    /// Index into `lines` of the current row.
    cur: usize,
    /// Half-line coordinate of `lines[0]` (the oldest row).
    front_coord: isize,
    /// Desired half-line coordinate.
    cur_line: isize,
    /// Max half-line coordinate seen on forward moves.
    max_line: isize,
    /// Pending blank half-lines not yet emitted.
    nblank_lines: usize,
    /// Column cursor.
    cur_col: usize,
    /// Rounding adjustment from the last `update_cur_line`.
    adjust: isize,
    /// Nodes flushed so far (only used for `-l` buffer limiting parity).
    nflushd_lines: usize,
    /// Rows allocated before the original head.
    extra_lines: usize,
    cur_set: Charset,
    last_set: Charset,
}

impl State {
    fn new() -> Self {
        let mut lines = VecDeque::new();
        lines.push_back(ColLine::default());
        Self {
            lines,
            cur: 0,
            front_coord: 0,
            cur_line: 0,
            max_line: 0,
            nblank_lines: 0,
            cur_col: 0,
            adjust: 0,
            nflushd_lines: 0,
            extra_lines: 0,
            cur_set: Charset::Normal,
            last_set: Charset::Normal,
        }
    }
}

/// wcwidth approximation matching glibc: NUL → 0, control → -1,
/// otherwise Unicode width (1 or 2).
fn wcwidth(c: char) -> isize {
    if c == '\0' {
        return 0;
    }
    match unicode_width::UnicodeWidthChar::width(c) {
        Some(w) => w as isize,
        None => -1,
    }
}

fn is_graphic(c: char) -> bool {
    !c.is_control() && !c.is_whitespace()
}

/// Handle a non-graphic character. Returns true if consumed.
fn handle_not_graphic(
    st: &mut State,
    opts: &ColOpts,
    ch: char,
    next: &mut dyn FnMut() -> Option<char>,
) -> bool {
    match ch {
        BS => {
            if st.cur_col == 0 {
                return true; // can't go back further
            }
            // width of last char on current row
            let w = st
                .lines
                .get(st.cur)
                .and_then(|l| l.chars.last())
                .map(|c| c.width.max(1))
                .unwrap_or(1);
            st.cur_col = st.cur_col.saturating_sub(w as usize);
            true
        }
        CR => {
            st.cur_col = 0;
            true
        }
        ESC => {
            match next() {
                Some(RLF) => st.cur_line -= 2,
                Some(RHLF) => st.cur_line -= 1,
                Some(FHLF) => {
                    st.cur_line += 1;
                    if st.cur_line > 0 && st.max_line < st.cur_line {
                        st.max_line = st.cur_line;
                    }
                }
                _ => {}
            }
            true
        }
        NL => {
            st.cur_line += 2;
            if st.cur_line > 0 && st.max_line < st.cur_line {
                st.max_line = st.cur_line;
            }
            st.cur_col = 0;
            true
        }
        SPACE => {
            st.cur_col += 1;
            true
        }
        SI => {
            st.cur_set = Charset::Normal;
            true
        }
        SO => {
            st.cur_set = Charset::Alternate;
            true
        }
        TAB => {
            st.cur_col |= 7;
            st.cur_col += 1;
            true
        }
        VT => {
            st.cur_line -= 2;
            true
        }
        _ => {
            if ch.is_whitespace() {
                let w = wcwidth(ch);
                if w > 0 {
                    st.cur_col += w as usize;
                }
                return true;
            }
            !opts.pass_unknown
        }
    }
}

/// Half-line coordinate of the current row.
fn this_line(st: &State) -> isize {
    st.front_coord + st.cur as isize
}

/// Move the current row to `cur_line` (in half-line units), allocating rows.
fn update_cur_line(st: &mut State, opts: &ColOpts) {
    st.adjust = 0;
    let mut nmove = st.cur_line - this_line(st);
    if !opts.fine {
        // round up to next line
        if st.cur_line & 1 != 0 {
            st.adjust = 1;
            nmove += 1;
        }
    }
    if nmove < 0 {
        let back = nmove.unsigned_abs().min(st.cur as usize) as isize;
        st.cur -= back as usize;
        nmove += back;
        if nmove < 0 {
            // Backed up past the first row: allocate new head rows.
            let rem = (-nmove) as usize;
            for _ in 0..rem {
                st.lines.push_front(ColLine::default());
            }
            st.front_coord -= rem as isize;
            st.cur = 0;
            st.extra_lines += rem;
        }
    } else {
        for _ in 0..nmove {
            if st.cur + 1 < st.lines.len() {
                st.cur += 1;
            } else {
                st.lines.push_back(ColLine::default());
                st.cur += 1;
            }
        }
    }
    // `-l` buffer limiting only affects when rows are emitted, never content;
    // with full buffering it is a no-op, but keep counters truthful.
    let ahead = this_line(st) - st.nflushd_lines as isize;
    if ahead > 0 && opts.max_bufd_lines + BUFFER_MARGIN <= ahead as usize {
        st.nflushd_lines += (ahead as usize) - opts.max_bufd_lines;
    }
}

/// Store one graphic character on the current row.
fn process_char(st: &mut State, opts: &ColOpts, ch: char, next: &mut dyn FnMut() -> Option<char>) {
    if !is_graphic(ch) {
        if handle_not_graphic(st, opts, ch, next) {
            return;
        }
        // -p: unknown control char falls through and is stored.
    }

    // upstream: (size_t)cur_line != this_line - adjust  (cast wraps negatives)
    if (st.cur_line as usize) != ((this_line(st) - st.adjust) as usize) {
        update_cur_line(st, opts);
    }

    let line = &mut st.lines[st.cur];
    let width = wcwidth(ch);
    let column = if st.cur_col > 0 { st.cur_col } else { 0 };
    if column < line_max_col(line) {
        line.needs_sort = true;
    }
    line.chars.push(ColChar {
        column,
        ch,
        width,
        set: st.cur_set,
    });
    if width > 0 {
        st.cur_col += width as usize;
    }
}

fn line_max_col(line: &ColLine) -> usize {
    line.chars.iter().map(|c| c.column).max().unwrap_or(0)
}

/// Emit `nb` pending blank half-lines (upstream `flush_blanks`).
fn flush_blanks_count(out: &mut Vec<u8>, mut nb: u64, fine: bool) {
    let mut half = false;
    if nb & 1 != 0 {
        if fine {
            half = true;
        } else {
            nb = nb.wrapping_add(1);
        }
    }
    nb /= 2;
    for _ in 0..nb {
        out.push(b'\n');
    }
    if half {
        out.push(ESC as u8);
        out.push(b'9');
        if nb == 0 {
            out.push(b'\r');
        }
    }
}

/// Emit pending blank half-lines.
fn flush_blanks(out: &mut Vec<u8>, st: &mut State, opts: &ColOpts) {
    flush_blanks_count(out, st.nblank_lines as u64, opts.fine);
    st.nblank_lines = 0;
}

/// Render one row (upstream `flush_line`).
fn flush_line(
    out: &mut Vec<u8>,
    line_chars: &[ColChar],
    needs_sort: bool,
    opts: &ColOpts,
    last_set: &mut Charset,
) {
    let mut chars: Vec<ColChar> = line_chars.to_vec();
    if needs_sort {
        // stable sort by column, preserving arrival order within a column
        chars.sort_by_key(|c| c.column);
    }
    let mut idx = 0usize;
    let mut last_col = 0usize;
    let nchars = chars.len();
    while idx < nchars {
        let this_col = chars[idx].column;
        let mut end = idx + 1;
        while end < nchars && chars[end].column == this_col {
            end += 1;
        }
        let run = &chars[idx..end];
        let remaining_after = nchars - end;

        if opts.no_backspaces {
            // print only the last character of the run
            let c = run.last().unwrap();
            if remaining_after > 0
                && chars[end].column < this_col.saturating_add(c.width.max(0) as usize)
            {
                idx = end;
                continue;
            }
            if last_col < this_col {
                emit_gap(out, last_col, this_col, opts);
                last_col = this_col;
            }
            emit_set_shift(out, last_set, c.set);
            out.extend(c.ch.to_string().bytes());
            last_col += c.width.max(0) as usize;
            idx = end;
            continue;
        }

        if last_col < this_col {
            emit_gap(out, last_col, this_col, opts);
            last_col = this_col;
        }
        for (j, c) in run.iter().enumerate() {
            emit_set_shift(out, last_set, c.set);
            out.extend(c.ch.to_string().bytes());
            if j + 1 < run.len() {
                for _ in 0..c.width.max(0) {
                    out.push(BS as u8);
                }
            }
        }
        let last = run.last().unwrap();
        last_col += last.width.max(0) as usize;
        idx = end;
    }
}

fn emit_set_shift(out: &mut Vec<u8>, last_set: &mut Charset, set: Charset) {
    if *last_set != set {
        match set {
            Charset::Normal => out.push(SI as u8),
            Charset::Alternate => out.push(SO as u8),
        }
        *last_set = set;
    }
}

fn emit_gap(out: &mut Vec<u8>, last_col: usize, this_col: usize, opts: &ColOpts) {
    if last_col >= this_col {
        return;
    }
    let mut nspace = this_col - last_col;
    if opts.compress_spaces && nspace > 1 {
        let ntabs = this_col / 8 - last_col / 8;
        if ntabs > 0 {
            nspace = this_col & 7;
            for _ in 0..ntabs {
                out.push(TAB as u8);
            }
        }
    }
    for _ in 0..nspace {
        out.push(SPACE as u8);
    }
}

/// Decode input bytes to chars; invalid UTF-8 bytes become literal `\xNN`.
fn decode_input(data: &[u8]) -> Vec<char> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        if b < 0x80 {
            out.push(b as char);
            i += 1;
            continue;
        }
        // try UTF-8 sequence
        let len = if b >= 0xf0 {
            4
        } else if b >= 0xe0 {
            3
        } else if b >= 0xc0 {
            2
        } else {
            0
        };
        let ok = len > 0
            && i + len <= data.len()
            && std::str::from_utf8(&data[i..i + len])
                .map(|s| s.chars().count() == 1)
                .unwrap_or(false);
        if ok {
            let s = std::str::from_utf8(&data[i..i + len]).unwrap();
            out.push(s.chars().next().unwrap());
            i += len;
        } else {
            out.push('\\');
            out.push('x');
            out.push(char::from_digit((b >> 4) as u32, 16).unwrap());
            out.push(char::from_digit((b & 0xf) as u32, 16).unwrap());
            i += 1;
        }
    }
    out
}

/// Filter `input` through col semantics, returning the output bytes.
pub fn col_filter(input: &[u8], opts: &ColOpts) -> Vec<u8> {
    let chars = decode_input(input);
    let mut st = State::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        i += 1;
        if ch == ESC {
            // upstream: ESC consumes exactly one following char via getwchar
            let consumed = handle_not_graphic(&mut st, opts, ch, &mut || {
                let c = chars.get(i).copied();
                if c.is_some() {
                    i += 1;
                }
                c
            });
            debug_assert!(consumed);
            continue;
        }
        let mut local_next = || -> Option<char> { None };
        process_char(&mut st, opts, ch, &mut local_next);
    }

    // EOF: advance current row to the last allocated row.
    while st.cur + 1 < st.lines.len() {
        st.cur += 1;
    }
    if st.max_line == 0 && st.cur_col == 0 {
        return Vec::new();
    }

    // Emit all rows in order, counting blank half-line rows.
    let mut out = Vec::new();
    let nlines = st.lines.len();
    for li in 0..nlines {
        let (empty, needs_sort, chars_snapshot) = {
            let line = &st.lines[li];
            (line.chars.is_empty(), line.needs_sort, line.chars.clone())
        };
        if !empty {
            flush_blanks(&mut out, &mut st, opts);
            flush_line(
                &mut out,
                &chars_snapshot,
                needs_sort,
                opts,
                &mut st.last_set,
            );
        }
        // upstream: nblank_lines++ for every flushed node, content or not
        st.nblank_lines += 1;
    }
    // upstream: closing SI is emitted before the trailing blank lines
    if st.last_set != Charset::Normal {
        out.push(SI as u8);
    }
    // final blank accounting (upstream tail of main). upstream uses size_t
    // arithmetic, so max_line - this_line wraps when this_line > max_line.
    let this_w = this_line(&st) as u64;
    let mut nb = (st.max_line as u64).wrapping_sub(this_w);
    if st.max_line & 1 != 0 {
        nb = nb.wrapping_add(1);
    } else if nb == 0 {
        nb = 2; // missing trailing newline
    }
    flush_blanks_count(&mut out, nb, opts.fine);
    out
}

/// Read stdin, filter, write stdout (CLI helper).
pub fn run_stdin(opts: &ColOpts) -> io::Result<()> {
    let mut data = Vec::new();
    io::stdin().read_to_end(&mut data)?;
    let out = col_filter(&data, opts);
    io::stdout().write_all(&out)
}
