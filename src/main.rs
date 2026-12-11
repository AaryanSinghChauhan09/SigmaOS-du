#![forbid(unsafe_code)]
use sigmaos_du::{parse_block_size, run, DuOptions, SizeMode};
use std::process::ExitCode;

fn usage() {
    println!("Usage: du [OPTION]... [FILE]...\n\nSummarize device usage of the set of FILEs, recursively for\ndirectories.\n\n  -a, --all              write counts for all files, not just directories\n  -b, --bytes            equivalent to '--apparent-size --block-size=1'\n  -c, --total            produce a grand total\n  -d, --max-depth=N      print the total for a directory only if it is N or fewer\n                         levels below the command line argument\n  -h, --human-readable   print sizes in human readable format (e.g., 1K 234M 2G)\n  -k                    like --block-size=1K\n  -m                    like --block-size=1M\n  -s, --summarize        display only a total for each argument\n  -x, --one-file-system  skip directories on different file systems\n      --apparent-size    print apparent sizes rather than device usage\n      --block-size=SIZE  scale sizes by SIZE before printing them\n      --count-links     count sizes many times if hard linked\n      --help        display this help and exit\n      --version     output version information and exit");
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help") {
        usage();
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version") {
        println!("du (SigmaOS) 0.1.0");
        return ExitCode::SUCCESS;
    }
    let mut opts = DuOptions::default();
    let mut files: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-a" | "--all" => opts.all = true,
            "-c" | "--total" => opts.total = true,
            "-s" | "--summarize" => opts.summarize = true,
            "-h" | "--human-readable" => opts.human = true,
            "-k" => {
                opts.block_size = 1024;
                opts.human = false;
            }
            "-m" => {
                opts.block_size = 1024 * 1024;
                opts.human = false;
            }
            "-x" | "--one-file-system" => opts.one_file_system = true,
            "-b" | "--bytes" => {
                opts.mode = SizeMode::Apparent;
                opts.block_size = 1;
                opts.human = false;
            }
            "--apparent-size" => opts.mode = SizeMode::Apparent,
            "--count-links" => opts.count_links = true,
            "-d" | "--max-depth" => {
                i += 1;
                if i < args.len() {
                    opts.max_depth = args[i].parse().ok();
                }
            }
            "--block-size" => {
                i += 1;
                if i < args.len() {
                    if let Some(bs) = parse_block_size(&args[i]) {
                        opts.block_size = bs;
                        opts.human = false;
                    }
                }
            }
            s if s.starts_with("--block-size=") => {
                if let Some(bs) = parse_block_size(&s[13..]) {
                    opts.block_size = bs;
                    opts.human = false;
                }
            }
            s if s.starts_with("--max-depth=") => {
                opts.max_depth = s[12..].parse().ok();
            }
            s if s.starts_with("-d") && s.len() > 2 => {
                opts.max_depth = s[2..].parse().ok();
            }
            s if s.starts_with('-') && s.len() > 1 => {
                // bundled short flags like -sh, -ah
                let mut chars = s[1..].chars().peekable();
                let mut ok = true;
                let mut bad = '?';
                while let Some(c) = chars.next() {
                    bad = c;
                    match c {
                        'a' => opts.all = true,
                        'c' => opts.total = true,
                        's' => opts.summarize = true,
                        'h' => opts.human = true,
                        'k' => {
                            opts.block_size = 1024;
                            opts.human = false;
                        }
                        'm' => {
                            opts.block_size = 1024 * 1024;
                            opts.human = false;
                        }
                        'x' => opts.one_file_system = true,
                        'b' => {
                            opts.mode = SizeMode::Apparent;
                            opts.block_size = 1;
                            opts.human = false;
                        }
                        'd' => {
                            let rest: String = chars.collect();
                            opts.max_depth = if rest.is_empty() {
                                i += 1;
                                args.get(i).and_then(|v| v.parse().ok())
                            } else {
                                rest.parse().ok()
                            };
                            break;
                        }
                        'B' => {
                            let rest: String = chars.collect();
                            let val = if rest.is_empty() {
                                i += 1;
                                args.get(i).cloned().unwrap_or_default()
                            } else {
                                rest
                            };
                            if let Some(bs) = parse_block_size(&val) {
                                opts.block_size = bs;
                                opts.human = false;
                            }
                            break;
                        }
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
                if !ok {
                    eprintln!("du: invalid option -- '{bad}'");
                    eprintln!("Try 'du --help' for more information.");
                    return ExitCode::from(1);
                }
            }
            _ => files.push(a.to_string()),
        }
        i += 1;
    }
    if opts.all && opts.summarize {
        eprintln!("du: cannot both summarize and show all entries");
        eprintln!("Try 'du --help' for more information.");
        return ExitCode::from(1);
    }
    if files.is_empty() {
        files.push(".".to_string());
    }
    let (out, code) = run(&files, &opts);
    print!("{out}");
    ExitCode::from(code as u8)
}
