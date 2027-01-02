#![forbid(unsafe_code)]

//! col — filter out reverse line feeds from input.

use sigmaos_col::{run_stdin, ColOpts};
use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

const USAGE: &str = "col [options]

Filter out reverse line feeds from standard input.

Options:
  -b, --no-backspaces    do not output backspaces
  -f, --fine             permit forward half line feeds
  -p, --pass             pass unknown control sequences
  -h, --tabs             convert spaces to tabs
  -x, --spaces           convert tabs to spaces
  -l, --lines NUM        buffer at least NUM lines
  -H, --help             display this help
  -V, --version          display version
";

fn bad_usage() -> ExitCode {
    eprintln!("col: bad usage");
    eprintln!("Try 'col --help' for more information.");
    ExitCode::from(1)
}

fn main() -> ExitCode {
    let mut opts = ColOpts::default();
    let mut saw_tabs = false;
    let mut saw_spaces = false;
    let argv: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        if a == "-h" || a == "--tabs" {
            if saw_spaces {
                eprintln!("col: options '--tabs' and '--spaces' are mutually exclusive");
                return bad_usage();
            }
            saw_tabs = true;
            opts.compress_spaces = true;
        } else if a == "-x" || a == "--spaces" {
            if saw_tabs {
                eprintln!("col: options '--tabs' and '--spaces' are mutually exclusive");
                return bad_usage();
            }
            saw_spaces = true;
            opts.compress_spaces = false;
        } else if a == "-b" || a == "--no-backspaces" {
            opts.no_backspaces = true;
        } else if a == "-f" || a == "--fine" {
            opts.fine = true;
        } else if a == "-p" || a == "--pass" {
            opts.pass_unknown = true;
        } else if a == "-l" || a == "--lines" {
            i += 1;
            let Some(v) = argv.get(i) else {
                return bad_usage();
            };
            match v.parse::<usize>() {
                Ok(n) => opts.max_bufd_lines = n.saturating_mul(2),
                Err(_) => {
                    eprintln!("col: bad -l argument");
                    return ExitCode::from(1);
                }
            }
        } else if let Some(rest) = a.strip_prefix("--lines=") {
            match rest.parse::<usize>() {
                Ok(n) => opts.max_bufd_lines = n.saturating_mul(2),
                Err(_) => {
                    eprintln!("col: bad -l argument");
                    return ExitCode::from(1);
                }
            }
        } else if a == "-H" || a == "--help" {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        } else if a == "-V" || a == "--version" {
            println!("col (sigmaos) 0.1.0");
            return ExitCode::SUCCESS;
        } else if a.starts_with('-') && a.len() > 1 && !a.starts_with("--") {
            // clustered short options, e.g. -bx, -l5
            let chars: Vec<char> = a[1..].chars().collect();
            let mut j = 0;
            while j < chars.len() {
                match chars[j] {
                    'b' => opts.no_backspaces = true,
                    'f' => opts.fine = true,
                    'p' => opts.pass_unknown = true,
                    'h' => {
                        if saw_spaces {
                            eprintln!(
                                "col: options '--tabs' and '--spaces' are mutually exclusive"
                            );
                            return bad_usage();
                        }
                        saw_tabs = true;
                        opts.compress_spaces = true;
                    }
                    'x' => {
                        if saw_tabs {
                            eprintln!(
                                "col: options '--tabs' and '--spaces' are mutually exclusive"
                            );
                            return bad_usage();
                        }
                        saw_spaces = true;
                        opts.compress_spaces = false;
                    }
                    'l' => {
                        let num: String = chars[j + 1..].iter().collect();
                        let num = if num.is_empty() {
                            i += 1;
                            match argv.get(i) {
                                Some(v) => v.clone(),
                                None => return bad_usage(),
                            }
                        } else {
                            num
                        };
                        match num.parse::<usize>() {
                            Ok(n) => opts.max_bufd_lines = n.saturating_mul(2),
                            Err(_) => {
                                eprintln!("col: bad -l argument");
                                return ExitCode::from(1);
                            }
                        }
                        break;
                    }
                    'H' => {
                        print!("{USAGE}");
                        return ExitCode::SUCCESS;
                    }
                    'V' => {
                        println!("col (sigmaos) 0.1.0");
                        return ExitCode::SUCCESS;
                    }
                    _ => return bad_usage(),
                }
                j += 1;
            }
        } else {
            return bad_usage();
        }
        i += 1;
    }
    match run_stdin(&opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "col: write failed: {e}");
            ExitCode::from(1)
        }
    }
}
