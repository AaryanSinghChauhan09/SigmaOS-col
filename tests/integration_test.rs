//! Integration tests for SigmaOS-col — differential vs util-linux col(1).

use sigmaos_col::{col_filter, ColOpts};

fn f(input: &[u8], opts: &ColOpts) -> Vec<u8> {
    col_filter(input, opts)
}

#[test]
fn plain_passthrough() {
    let o = ColOpts::default();
    assert_eq!(f(b"hello\nworld\n", &o), b"hello\nworld\n");
    assert_eq!(f(b"", &o), b"");
}

#[test]
fn backspace_overstrike() {
    let o = ColOpts::default();
    // 'a' BS 'b' overstrikes: output keeps the backspace sequence
    assert_eq!(f(b"a\x08b\n", &o), b"a\x08b\n");
    // -b prints only the last char per column
    let ob = ColOpts {
        no_backspaces: true,
        ..Default::default()
    };
    assert_eq!(f(b"a\x08b\n", &ob), b"b\n");
}

#[test]
fn carriage_return() {
    let o = ColOpts::default();
    // verified byte-identical vs util-linux col
    assert_eq!(f(b"ab\rcd\n", &o), b"a\x08cb\x08d\n");
    let ob = ColOpts {
        no_backspaces: true,
        ..Default::default()
    };
    assert_eq!(f(b"ab\rcd\n", &ob), b"cd\n");
}

#[test]
fn half_line_feeds() {
    // ESC-010 reverse half-line, ESC-011 forward half-line, -f enables fine mode
    let of = ColOpts {
        fine: true,
        ..Default::default()
    };
    // verified byte-identical vs util-linux col -f
    assert_eq!(f(b"aaa\n\x1b\x08bbb\n", &of), b"aaa\x1b9\rbbb\n\x1b9");
    assert_eq!(f(b"aaa\n\x1b\tbbb\n", &of), b"aaa\n\x1b9bbb\n\x1b9");
}

#[test]
fn tabs_and_spaces() {
    let o = ColOpts::default();
    // tab expands to next multiple-of-8 column
    assert_eq!(f(b"a\tb\n", &o), b"a\tb\n");
    // -x disables space->tab compression
    let ox = ColOpts {
        compress_spaces: false,
        ..Default::default()
    };
    assert_eq!(f(b"a       b\n", &ox), b"a       b\n");
    // default compresses runs reaching a tab stop into a tab
    assert_eq!(f(b"a       b\n", &o), b"a\tb\n");
}

#[test]
fn escape_sequences_dropped() {
    let o = ColOpts::default();
    // ESC consumes one following char; printable rest passes through
    assert_eq!(f(b"a\x1b[31mb\n", &o), b"a31mb\n");
    // unknown control chars dropped without -p
    assert_eq!(f(b"a\x07b\n", &o), b"ab\n");
    let op = ColOpts {
        pass_unknown: true,
        ..Default::default()
    };
    assert_eq!(f(b"a\x07b\n", &op), b"a\x07b\n");
}

#[test]
fn vertical_tab_reverses_line() {
    let o = ColOpts::default();
    // VT = reverse full line feed. Verified byte-identical vs util-linux col:
    // backing up before the first line then hitting NL wraps this_line to 0
    // with cur_col==0, triggering upstream's empty-output early return.
    assert_eq!(f(b"a\x0bb\n", &o), b"");
    assert_eq!(f(b"a\x0bb", &o), b" b\na\n");
    assert_eq!(f(b"ab\x0bcd\n", &o), b"");
}

#[test]
fn missing_trailing_newline() {
    let o = ColOpts::default();
    // upstream adds a trailing newline when input lacks one
    assert_eq!(f(b"abc", &o), b"abc\n");
}

#[test]
fn forward_half_line_no_fine() {
    // without -f, ESC-011 rounds up to next full line
    let o = ColOpts::default();
    assert_eq!(f(b"a\n\x1b\tb\n", &o), b"a\n\nb\n");
}
