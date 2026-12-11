#![forbid(unsafe_code)]
use sigmaos_du::{disk_usage, human};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "--version") {
        println!("Usage: du [OPTION]... [FILE]...\n\nSummarize device usage of the set of FILEs, recursively for\ndirectories.\n\n  -a, --all              write counts for all files, not just directories\n  -b, --bytes            equivalent to '--apparent-size --block-size=1'\n  -c, --total            produce a grand total\n  -d, --max-depth=N      print the total for a directory only if it is N or fewer\n                         levels below the command line argument\n  -h, --human-readable   print sizes in human readable format (e.g., 1K 234M 2G)\n  -k                    like --block-size=1K\n  -m                    like --block-size=1M\n  -s, --summarize        display only a total for each argument\n  -x, --one-file-system  skip directories on different file systems\n      --apparent-size    print apparent sizes rather than device usage\n      --block-size=SIZE  scale sizes by SIZE before printing them\n      --help        display this help and exit\n      --version     output version information and exit");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version") {
        println!("du (SigmaOS) 0.1.0");
        return ExitCode::SUCCESS;
    }
    let human_readable = args.iter().any(|a| a == "-h" || a == "--human-readable");
    let summarize = args.iter().any(|a| a == "-s" || a == "--summarize");
    let files: Vec<String> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .cloned()
        .collect();
    let paths = if files.is_empty() {
        vec![".".to_string()]
    } else {
        files
    };
    let mut status = ExitCode::SUCCESS;
    let mut grand = 0u64;
    for p in &paths {
        match disk_usage(p) {
            Ok(n) => {
                grand += n;
                if summarize || !p_is_dir(p) {
                    print_size(n, p, human_readable);
                }
            }
            Err(e) => {
                eprintln!("du: cannot access '{p}': {e}");
                status = ExitCode::from(1);
            }
        }
    }
    if args.iter().any(|a| a == "-c" || a == "--total") {
        println!(
            "{}\ttotal",
            if human_readable {
                human(grand)
            } else {
                (grand / 1024).to_string()
            }
        );
    }
    status
}

fn p_is_dir(p: &str) -> bool {
    std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

fn print_size(n: u64, path: &str, human_readable: bool) {
    if human_readable {
        println!("{}\t{}", human(n), path);
    } else {
        println!("{}\t{}", n / 1024, path);
    }
}
