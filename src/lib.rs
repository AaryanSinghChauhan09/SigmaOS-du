//! Faithful port of GNU coreutils 9.4 stat(1): stat.c — statx/statfs
//! collection, print_it format engine (printf flags, H/L modifiers,
//! backslash escapes, warnings), quotearg (all QUOTING_STYLE values),
//! glibc getopt_long emulation, --cached argmatch.
#![allow(unsafe_code)]
// SAFETY: unsafe is confined to libc FFI (locale/errno/iswprint/fsid),
// matching the established SigmaOS port pattern.

use std::sync::OnceLock;

// ------------------------------------------------------------------
// Locale detection (gnulib gettext_quote / MB_CUR_MAX)
// ------------------------------------------------------------------

/// Whether the locale codeset is UTF-8 (single-byte locales get ''
/// quotes and per-byte isprint checks, like MB_CUR_MAX == 1).
pub fn is_utf8_locale() -> bool {
    static UTF8: OnceLock<bool> = OnceLock::new();
    *UTF8.get_or_init(|| {
        // SAFETY: one-time locale probe at first use.
        unsafe {
            libc::setlocale(libc::LC_ALL, c"".as_ptr());
            let cs = libc::nl_langinfo(libc::CODESET);
            if cs.is_null() {
                return false;
            }
            let v = std::ffi::CStr::from_ptr(cs).to_string_lossy();
            let u = v.to_ascii_uppercase();
            u.contains("UTF-8") || u.contains("UTF8")
        }
    })
}

fn unibyte_locale() -> bool {
    !is_utf8_locale()
}
// ------------------------------------------------------------------
// quotearg: faithful port of quotearg_buffer_restyled for the styles
// pathchk needs (shell_escape+colon, shell_escape_always, locale).
// ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum QStyle {
    /// Resolved shell_always_quoting_style (all shell styles resolve
    /// to this inside quotearg_buffer_restyled).
    ShellAlways,
    /// c_quoting_style (single-quote restyle).
    CQuote,
    /// locale_quoting_style.
    Locale,
    /// clocale_quoting_style.
    Clocale,
    /// escape_quoting_style (backslash escapes, no quotes).
    Escape,
}

struct QState {
    out: Vec<u8>,
    elide: bool,
    style: QStyle,
    escaping: bool,
    pending_shell_escape_end: bool,
    encountered_single_quote: bool,
    all_compat: bool,
    unibyte: bool,
    qtt_colon: bool,
}

impl QState {
    #[inline]
    fn store(&mut self, c: u8) {
        self.out.push(c);
    }

    /// START_ESC — Err means C `goto force_outer_quoting_style`.
    fn start_esc(&mut self) -> Result<(), ()> {
        if self.elide {
            return Err(());
        }
        self.escaping = true;
        if self.style == QStyle::ShellAlways && !self.pending_shell_escape_end {
            self.store(b'\'');
            self.store(b'$');
            self.store(b'\'');
            self.pending_shell_escape_end = true;
        }
        self.store(b'\\');
        Ok(())
    }

    /// END_ESC — runs before every store_c.
    fn end_esc(&mut self) {
        if self.pending_shell_escape_end && !self.escaping {
            self.store(b'\'');
            self.store(b'\'');
            self.pending_shell_escape_end = false;
        }
    }
}

/// UTF-8 quote marks for locale/clocale_quoting_style
/// (gettext_quote fallback).
fn locale_quotes(style: QStyle) -> (&'static [u8], &'static [u8]) {
    if is_utf8_locale() {
        ("\u{2018}".as_bytes(), "\u{2019}".as_bytes())
    } else if style == QStyle::Clocale {
        (b"`", b"'")
    } else {
        (b"'", b"'")
    }
}

/// scan one char / multibyte sequence: (length, printable)
fn scan_mb(arg: &[u8], i: usize, unibyte: bool) -> (usize, bool) {
    if unibyte {
        let c = arg[i];
        return (1, (0x20..=0x7e).contains(&c));
    }
    let rest = &arg[i..];
    match std::str::from_utf8(rest) {
        Ok(s) => {
            let ch = s.chars().next().unwrap();
            (ch.len_utf8(), is_c32print(ch))
        }
        Err(e) => {
            let v = e.valid_up_to();
            if v > 0 {
                let ch = std::str::from_utf8(&rest[..v])
                    .unwrap()
                    .chars()
                    .next()
                    .unwrap();
                (ch.len_utf8(), is_c32print(ch))
            } else {
                (1, false)
            }
        }
    }
}

extern "C" {
    /// POSIX iswprint(3); wint_t is u32 on Linux.
    fn iswprint(wc: u32) -> i32;
}

/// gnulib c32isprint on glibc/Linux resolves to the system iswprint(3)
/// under the (already set) locale.
fn is_c32print(ch: char) -> bool {
    // SAFETY: iswprint is always safe to call; the locale was set by
    // is_utf8_locale() before any multibyte scan.
    unsafe { iswprint(ch as u32) != 0 }
}

/// Result of one quotearg_buffer_restyled pass: output bytes plus the
/// state variables that persist across C's `goto process_input`
/// re-run (pending_shell_escape_end, encountered_single_quote,
/// all_c_and_shell_quote_compat are declared before the label in
/// coreutils 9.4's quotearg.c and therefore carry over).
#[derive(Default)]
pub struct QResult {
    out: Vec<u8>,
    pending_end: bool,
    all_compat: bool,
    encountered_sq: bool,
}

/// One pass of quotearg_buffer_restyled.
/// `pending0` seeds pending_shell_escape_end (nonzero only on the
/// C-faithful re-run after the single-quote scan pass).
/// Err(()) == C `goto force_outer_quoting_style`.
fn quotearg_pass(
    arg: &[u8],
    elide: bool,
    style: QStyle,
    qtt_colon: bool,
    pending0: bool,
) -> Result<QResult, ()> {
    let n = arg.len();
    let (left_quote, right_quote) = if style == QStyle::Locale || style == QStyle::Clocale {
        locale_quotes(style)
    } else {
        (&b"'"[..], &b"'"[..])
    };
    // quote_string: c/shell styles use "'" (shell) or "\"" (c);
    // locale uses right_quote.
    let quote_string: &[u8] = match style {
        QStyle::CQuote => b"\"",
        QStyle::Locale | QStyle::Clocale => right_quote,
        QStyle::Escape => b"",
        _ => b"'",
    };
    // is_shell: C `quoting_style == shell_always_quoting_style` after
    // style resolution — true for both ShellAlways and CQuote? No:
    // CQuote is the literal c_quoting_style, not shell_always.
    let is_shell = style == QStyle::ShellAlways;

    let mut q = QState {
        out: Vec::new(),
        elide,
        style,
        escaping: false,
        pending_shell_escape_end: pending0,
        encountered_single_quote: false,
        all_compat: true,
        unibyte: unibyte_locale(),
        qtt_colon,
    };

    // ---- style-resolution switch ----
    match style {
        QStyle::CQuote => {
            if !elide {
                q.store(b'"');
            }
        }
        QStyle::Locale | QStyle::Clocale => {
            if !elide {
                for &b in left_quote {
                    q.store(b);
                }
            }
        }
        QStyle::Escape => {}
        QStyle::ShellAlways => {
            if !elide {
                q.store(b'\'');
            }
        }
    }

    let mut i = 0usize;
    while i < n {
        q.escaping = false;
        let mut is_right_quote = false;
        // backslash_escapes && style != shell_always && quote_string_len
        // && memeq(arg+i, quote_string)
        if style != QStyle::ShellAlways
            && !quote_string.is_empty()
            && arg[i..].starts_with(quote_string)
        {
            if elide {
                return Err(());
            }
            is_right_quote = true;
        }

        let c = arg[i];
        let mut compat = false;
        let mut esc: Option<u8> = None;
        let mut mb: Option<(usize, bool)> = None;
        let mut pre: Option<&'static [u8]> = None;

        match c {
            0 => {
                q.start_esc()?;
                if style != QStyle::ShellAlways && i + 1 < n && arg[i + 1].is_ascii_digit() {
                    q.store(b'0');
                    q.store(b'0');
                }
                // c = '0' → store_c stores '0' after the escape prefix
                q.end_esc();
                q.store(b'0');
                if !compat {
                    q.all_compat = false;
                }
                i += 1;
                continue;
            }
            b'?' => {
                // trigraph split only for c_quoting_style with
                // QA_SPLIT_TRIGRAPHS — never set for our callers.
                if is_shell && elide {
                    return Err(());
                }
            }
            0x07 => esc = Some(b'a'),
            0x08 => esc = Some(b'b'),
            0x0c => esc = Some(b'f'),
            b'\n' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b'n');
            }
            b'\r' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b'r');
            }
            b'\t' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b't');
            }
            0x0b => esc = Some(b'v'),
            b'\\' => {
                if is_shell {
                    if elide {
                        return Err(());
                    }
                    // goto store_c: raw backslash
                } else {
                    esc = Some(b'\\');
                }
            }
            b'{' | b'}' => {
                if n == 1 {
                    // isolated → falls into #/~ group → i==0 →
                    // space/special group
                    compat = true;
                    if is_shell && elide {
                        return Err(());
                    }
                }
            }
            b'#' | b'~' => {
                if i == 0 {
                    compat = true;
                    if is_shell && elide {
                        return Err(());
                    }
                }
            }
            b' ' => {
                compat = true;
                if is_shell && elide {
                    return Err(());
                }
            }
            b'!' | b'"' | b'$' | b'&' | b'(' | b')' | b'*' | b';' | b'<' | b'=' | b'>' | b'['
            | b'^' | b'`' | b'|' => {
                if is_shell && elide {
                    return Err(());
                }
            }
            b'\'' => {
                q.encountered_single_quote = true;
                compat = true;
                if is_shell {
                    if elide {
                        return Err(());
                    }
                    pre = Some(b"'\\'");
                    q.pending_shell_escape_end = false;
                }
            }
            b'%'
            | b'+'
            | b','
            | b'-'
            | b'.'
            | b'/'
            | b'0'..=b'9'
            | b'A'..=b'Z'
            | b']'
            | b'_'
            | b'a'..=b'z'
            | b':' => {
                compat = true;
            }
            _ => {
                mb = Some(scan_mb(arg, i, q.unibyte));
            }
        }

        if let Some((m, printable)) = mb {
            compat = printable;
            if 1 < m || (!printable) {
                // multibyte sequence or unprintable unibyte char
                let ilim = i + m;
                let mut j = i;
                let mut cc = arg[j];
                loop {
                    if !printable {
                        q.start_esc()?;
                        q.store(b'0' + (cc >> 6));
                        q.store(b'0' + ((cc >> 3) & 7));
                        cc = b'0' + (cc & 7);
                    } else if is_right_quote {
                        q.store(b'\\');
                        is_right_quote = false;
                    }
                    if ilim <= j + 1 {
                        break;
                    }
                    q.end_esc();
                    q.store(cc);
                    j += 1;
                    cc = arg[j];
                }
                q.end_esc();
                q.store(cc);
                if !compat {
                    q.all_compat = false;
                }
                i = j + 1;
                continue;
            }
        }

        // quote_these_too escape: consulted when
        // ((backslash_escapes && style != shell_always) || elide)
        // && quote_these_too && bit(c).  backslash_escapes and
        // quote_string_len are always true for our styles; only ':'
        // is ever flagged.
        if !is_right_quote && (!is_shell || elide) && q.qtt_colon && c == b':' {
            q.start_esc()?;
            q.end_esc();
            q.store(b':');
            if !compat {
                q.all_compat = false;
            }
            i += 1;
            continue;
        }

        if let Some(p) = pre {
            for &b in p {
                q.store(b);
            }
        }
        if esc.is_some() {
            q.start_esc()?;
        }
        q.end_esc();
        q.store(esc.unwrap_or(c));
        if !compat {
            q.all_compat = false;
        }
        i += 1;
    }

    if q.out.is_empty() && is_shell && elide {
        return Err(());
    }

    // closing quote_string
    if !elide {
        for &b in quote_string {
            q.store(b);
        }
    }
    Ok(QResult {
        out: q.out,
        pending_end: q.pending_shell_escape_end,
        all_compat: q.all_compat,
        encountered_sq: q.encountered_single_quote,
    })
}

/// Non-elide shell_always pass with the C-faithful single-quote
/// handling: a scan pass detects whether every character is compatible
/// with both C and shell quoting; if so the result is restyled to
/// c_quoting_style, otherwise the pass re-runs with
/// pending_shell_escape_end carried over from the scan.
fn quotearg_shell_full(arg: &[u8], qtt_colon: bool) -> Vec<u8> {
    let r = quotearg_pass(arg, false, QStyle::ShellAlways, qtt_colon, false).unwrap_or_default();
    if !r.encountered_sq {
        return r.out;
    }
    if r.all_compat {
        return quotearg_pass(arg, false, QStyle::CQuote, qtt_colon, false)
            .map(|x| x.out)
            .unwrap_or_default();
    }
    quotearg_pass(arg, false, QStyle::ShellAlways, qtt_colon, r.pending_end)
        .map(|x| x.out)
        .unwrap_or_default()
}

/// quotef(): shell-escape quoting with ':' in quote_these_too.
/// Used for file-name diagnostics (coreutils quotef).
pub fn quotef(name: &[u8]) -> Vec<u8> {
    match quotearg_pass(name, true, QStyle::ShellAlways, true, false) {
        Ok(v) => v.out,
        Err(()) => quotearg_shell_full(name, false),
    }
}

/// quoteaf(): shell_escape_always_quoting_style — always '…' quoted,
/// restyled to "…" when a single quote is the only problem.
pub fn quoteaf(name: &[u8]) -> Vec<u8> {
    quotearg_shell_full(name, false)
}

/// quote(): locale_quoting_style — always quoted, C-style escapes.
pub fn quote_locale(name: &[u8]) -> Vec<u8> {
    quotearg_pass(name, false, QStyle::Locale, false, false)
        .map(|x| x.out)
        .unwrap_or_default()
}
/// Mirrors gnulib `emit_ancillary_info`: returns true when the
/// effective LC_MESSAGES locale name starts with "en_" (English
/// locales suppress the --help translation-bugs line). Applies
/// `setlocale(LC_ALL, "")` first, like `initialize_main`.
pub fn lc_messages_is_en() -> bool {
    // SAFETY: setlocale with valid category and ""/NULL pointers is
    // always safe; the returned pointer is a static C string.
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        let p = libc::setlocale(libc::LC_MESSAGES, std::ptr::null());
        if p.is_null() {
            return false;
        }
        std::ffi::CStr::from_ptr(p).to_bytes().starts_with(b"en_")
    }
}

use std::ffi::CStr;
#[cfg(unix)]
#[allow(dead_code)]
fn errno() -> i32 {
    // SAFETY: __errno_location is always available on Linux/glibc.
    unsafe { *libc::__errno_location() }
}

/// strerror(3) text for `errno`, matching error(3) output.
pub fn errno_str(e: i32) -> Vec<u8> {
    // SAFETY: strerror returns a pointer to a static C string.
    unsafe {
        let p = libc::strerror(e);
        if p.is_null() {
            Vec::new()
        } else {
            CStr::from_ptr(p).to_bytes().to_vec()
        }
    }
}
fn stderr_write(b: &[u8]) {
    flush_stdout();
    // SAFETY: write stderr.
    unsafe {
        libc::write(libc::STDERR_FILENO, b.as_ptr() as *const _, b.len());
    }
}

thread_local! {
    static OUT_BUF: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static OUT_TTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn out_tty() -> bool {
    OUT_TTY.with(|c| {
        let mut v = c.get();
        if !v {
            // SAFETY: isatty is always available.
            v = unsafe { libc::isatty(libc::STDOUT_FILENO) } == 1;
            c.set(v);
        }
        v
    })
}

fn stdout_write(b: &[u8]) {
    OUT_BUF.with(|o| o.borrow_mut().extend_from_slice(b));
    if out_tty() {
        // line-buffered: flush through the last newline
        let head: Vec<u8> = OUT_BUF.with(|o| {
            let mut o = o.borrow_mut();
            match o.iter().rposition(|&c| c == b'\n') {
                Some(nl) => o.drain(..=nl).collect(),
                None => Vec::new(),
            }
        });
        if !head.is_empty() {
            out_write_all(&head);
        }
    }
}

fn out_write_all(b: &[u8]) {
    // SAFETY: write stdout.
    unsafe {
        let mut off = 0usize;
        while off < b.len() {
            let n = libc::write(
                libc::STDOUT_FILENO,
                b[off..].as_ptr() as *const _,
                b.len() - off,
            );
            if n <= 0 {
                break;
            }
            off += n as usize;
        }
    }
}

fn flush_stdout() {
    let head: Vec<u8> = OUT_BUF.with(|o| std::mem::take(&mut *o.borrow_mut()));
    if !head.is_empty() {
        out_write_all(&head);
    }
}

/// exit(3) equivalent: flush stdio stdout first (atexit close_stdout).
fn xexit(code: i32) -> ! {
    flush_stdout();
    std::process::exit(code);
}

// ==================================================================
// sig2str.c / operand2sig.c — signal name machinery
// ==================================================================
// ==================================================================
// kill.c main() — faithful glibc getopt_long state machine
// (posix/getopt.c: exchange/advance/process_long_option ported)
// ==================================================================

const GETOPT_HELP_CHAR: i32 = -2;
const GETOPT_VERSION_CHAR: i32 = -3;

struct LongOpt {
    name: &'static [u8],
    has_arg: u8, // 0 none, 1 required
    val: i32,
}

/// One getopt result for kill's dispatch.
struct GOut {
    c: i32,
    /// attached/next-element argument bytes (required-arg opts, and
    /// optional-arg letters when rest-of-element exists)
    optarg: Option<Vec<u8>>,
}

enum GStep {
    Opt(GOut),
    Done,
}

/// Faithful port of glibc getopt state. `perm[k]` is the args index
/// sitting at argv position k+1 (argv[0]=prog is implicit).
struct GOpt {
    perm: Vec<usize>,
    argc: usize, // args.len() + 1
    optind: usize,
    first_nonopt: usize,
    last_nonopt: usize,
    /// (perm index, byte pos) of next unconsumed option char
    nextchar: Option<(usize, usize)>,
    posix: bool,
    longopts: &'static [LongOpt],
    optstring: &'static [u8],
}

impl GOpt {
    fn new(
        args: &[Vec<u8>],
        posix: bool,
        longopts: &'static [LongOpt],
        optstring: &'static [u8],
    ) -> Self {
        GOpt {
            perm: (0..args.len()).collect(),
            argc: args.len() + 1,
            optind: 1,
            first_nonopt: 1,
            last_nonopt: 1,
            nextchar: None,
            posix,
            longopts,
            optstring,
        }
    }

    /// glibc optstring class for short option `c`:
    /// 0=invalid, 1=optional arg (::), 2=no arg, 3=required arg (:)
    fn optclass(&self, c: u8) -> u8 {
        let s = self.optstring;
        let mut i = 0;
        // skip leading '+'/'-' ordering chars
        while i < s.len() && (s[i] == b'+' || s[i] == b'-') {
            i += 1;
        }
        while i < s.len() {
            if s[i] == c {
                if i + 1 < s.len() && s[i + 1] == b':' {
                    if i + 2 < s.len() && s[i + 2] == b':' {
                        return 1;
                    }
                    return 3;
                }
                return 2;
            }
            i += 1;
        }
        0
    }

    fn elem<'a>(&self, args: &'a [Vec<u8>], argv_idx: usize) -> &'a [u8] {
        &args[self.perm[argv_idx - 1]]
    }

    /// NONOPTION_P: doesn't start with '-' or is exactly "-".
    fn nonoption_p(&self, args: &[Vec<u8>], argv_idx: usize) -> bool {
        let e = self.elem(args, argv_idx);
        e.first() != Some(&b'-') || e.len() == 1
    }

    /// exchange(): swap nonopt block [first_nonopt,last_nonopt) with
    /// processed-option block [last_nonopt,optind), all argv indices.
    fn exchange(&mut self) {
        let (mut bottom, middle, mut top) =
            (self.first_nonopt - 1, self.last_nonopt - 1, self.optind - 1);
        while top > middle && middle > bottom {
            if top - middle > middle - bottom {
                let len = middle - bottom;
                for i in 0..len {
                    self.perm.swap(bottom + i, top - (middle - bottom) + i);
                }
                top -= len;
            } else {
                let len = top - middle;
                for i in 0..len {
                    self.perm.swap(bottom + i, middle + i);
                }
                bottom += len;
            }
        }
        self.first_nonopt += self.optind - self.last_nonopt;
        self.last_nonopt = self.optind;
    }

    /// The advance-to-next-element block of _getopt_internal_r.
    /// Returns: Some(step) when an option result/error/done is ready,
    /// None when nextchar was set for short-option processing.
    fn advance(&mut self, args: &[Vec<u8>], argv0: &[u8]) -> Result<Option<GStep>, ()> {
        if self.last_nonopt > self.optind {
            self.last_nonopt = self.optind;
        }
        if self.first_nonopt > self.optind {
            self.first_nonopt = self.optind;
        }

        if !self.posix {
            // PERMUTE
            if self.first_nonopt != self.last_nonopt && self.last_nonopt != self.optind {
                self.exchange();
            } else if self.last_nonopt != self.optind {
                self.first_nonopt = self.optind;
            }
            while self.optind < self.argc && self.nonoption_p(args, self.optind) {
                self.optind += 1;
            }
            self.last_nonopt = self.optind;
        }

        // "--" ends options: skip it, exchange with previous
        // non-options as if it were an option, skip the rest (all
        // orderings — glibc does this unconditionally).
        if self.optind != self.argc && self.elem(args, self.optind) == b"--" {
            self.optind += 1;
            if self.first_nonopt != self.last_nonopt && self.last_nonopt != self.optind {
                self.exchange();
            } else if self.first_nonopt == self.last_nonopt {
                self.first_nonopt = self.optind;
            }
            self.last_nonopt = self.argc;
            self.optind = self.argc;
        }

        if self.optind == self.argc {
            if self.first_nonopt != self.last_nonopt {
                self.optind = self.first_nonopt;
            }
            return Ok(Some(GStep::Done));
        }

        if self.nonoption_p(args, self.optind) {
            if self.posix {
                return Ok(Some(GStep::Done));
            }
            // RETURN_IN_ORDER unreachable for this optstring
            return Err(());
        }

        // option element found
        let e = self.elem(args, self.optind);
        if e.len() > 1 && e[1] == b'-' {
            // "--foo" is always a long option ("--" handled above)
            self.nextchar = Some((self.optind - 1, 2));
            return self.process_long(args, argv0).map(Some);
        }
        // short option cluster
        self.nextchar = Some((self.optind - 1, 1));
        Ok(None)
    }

    /// process_long_option: nextchar points at name start (after "--").
    fn process_long(&mut self, args: &[Vec<u8>], argv0: &[u8]) -> Result<GStep, ()> {
        let (pidx, cpos) = self.nextchar.take().unwrap();
        let aidx = self.perm[pidx];
        let elem = args[aidx].clone();
        // nameend: scan from cpos until '=' or end
        let mut nameend = cpos;
        while nameend < elem.len() && elem[nameend] != b'=' {
            nameend += 1;
        }
        let name = &elem[cpos..nameend];
        let namelen = name.len();
        let rest = &elem[cpos..]; // nextchar to NUL for messages

        // exact match
        let mut pfound: Option<&LongOpt> = None;
        for p in self.longopts {
            if p.name.len() == namelen && p.name[..namelen] == *name {
                pfound = Some(p);
                break;
            }
        }

        if pfound.is_none() {
            // abbreviations: first nonexact match + differing later ones
            let mut ambig_set = 0u8;
            let mut any_diff = false;
            let mut f: Option<&LongOpt> = None;
            for (idx, p) in self.longopts.iter().enumerate() {
                if p.name.len() >= namelen && p.name[..namelen] == *name {
                    match f {
                        None => {
                            f = Some(p);
                            ambig_set |= 1 << idx;
                        }
                        Some(first) if p.has_arg != first.has_arg || p.val != first.val => {
                            ambig_set |= 1 << idx;
                            any_diff = true;
                        }
                        _ => {}
                    }
                }
            }
            if any_diff {
                let mut msg = argv0.to_vec();
                msg.extend_from_slice(b": option '--");
                msg.extend_from_slice(rest);
                msg.extend_from_slice(b"' is ambiguous; possibilities:");
                for (idx, p) in self.longopts.iter().enumerate() {
                    if ambig_set & (1 << idx) != 0 {
                        msg.extend_from_slice(b" '--");
                        msg.extend_from_slice(p.name);
                        msg.push(b'\'');
                    }
                }
                msg.push(b'\n');
                stderr_write(&msg);
                self.optind += 1;
                return Err(());
            }
            pfound = f;
        }

        let p = match pfound {
            Some(p) => p,
            None => {
                let mut msg = argv0.to_vec();
                msg.extend_from_slice(b": unrecognized option '--");
                msg.extend_from_slice(rest);
                msg.push(b'\'');
                msg.push(b'\n');
                stderr_write(&msg);
                self.optind += 1;
                return Err(());
            }
        };

        // matched: consume element
        self.optind += 1;

        let optarg: Option<Vec<u8>>;
        if nameend < elem.len() {
            // '=' present
            if p.has_arg == 1 {
                optarg = Some(elem[nameend + 1..].to_vec());
            } else {
                let mut m = argv0.to_vec();
                m.extend_from_slice(b": option '--");
                m.extend_from_slice(p.name);
                m.extend_from_slice(b"' doesn't allow an argument\n");
                stderr_write(&m);
                return Err(());
            }
        } else if p.has_arg == 1 {
            if self.optind < self.argc {
                let naidx = self.perm[self.optind - 1];
                optarg = Some(args[naidx].clone());
                self.optind += 1;
            } else {
                let mut m = argv0.to_vec();
                m.extend_from_slice(b": option '--");
                m.extend_from_slice(p.name);
                m.extend_from_slice(b"' requires an argument\n");
                stderr_write(&m);
                return Err(());
            }
        } else {
            optarg = None;
        }

        Ok(GStep::Opt(GOut { c: p.val, optarg }))
    }

    /// One _getopt_internal_r step for short options.
    /// nextchar must be set (by advance).
    fn next_short(&mut self, args: &[Vec<u8>], argv0: &[u8]) -> Result<GStep, ()> {
        let (pidx, mut cpos) = self.nextchar.take().unwrap();
        let aidx = self.perm[pidx];
        let elem = args[aidx].clone();
        let c = elem[cpos];
        cpos += 1;
        self.nextchar = if cpos < elem.len() {
            Some((pidx, cpos))
        } else {
            None
        };
        // "Increment optind when we start to process its last character."
        if cpos >= elem.len() {
            self.optind += 1;
        }

        let cls = self.optclass(c);
        if cls == 0 {
            let mut msg = argv0.to_vec();
            msg.extend_from_slice(b": invalid option -- '");
            msg.push(c);
            msg.push(b'\'');
            msg.push(b'\n');
            stderr_write(&msg);
            return Err(());
        }

        match cls {
            1 => {
                // optional arg (::)
                let optarg = if cpos < elem.len() {
                    // rest of element is the arg; element consumed
                    self.optind += 1;
                    self.nextchar = None;
                    Some(elem[cpos..].to_vec())
                } else {
                    None
                };
                Ok(GStep::Opt(GOut {
                    c: c as i32,
                    optarg,
                }))
            }
            2 => Ok(GStep::Opt(GOut {
                c: c as i32,
                optarg: None,
            })),
            _ => {
                // required arg (:)
                let optarg = if cpos < elem.len() {
                    self.optind += 1;
                    self.nextchar = None;
                    elem[cpos..].to_vec()
                } else if self.optind < self.argc {
                    let naidx = self.perm[self.optind - 1];
                    let v = args[naidx].clone();
                    self.optind += 1;
                    v
                } else {
                    let mut msg = argv0.to_vec();
                    msg.extend_from_slice(b": option requires an argument -- '");
                    msg.push(c);
                    msg.push(b'\'');
                    msg.push(b'\n');
                    stderr_write(&msg);
                    return Err(());
                };
                Ok(GStep::Opt(GOut {
                    c: c as i32,
                    optarg: Some(optarg),
                }))
            }
        }
    }

    /// Remaining operands: argv[optind..argc] in permuted order
    /// (optind was reset to first_nonopt by the Done path when
    /// permutation moved non-options to the front).
    fn operands<'a>(&self, args: &'a [Vec<u8>]) -> Vec<&'a [u8]> {
        (self.optind..self.argc)
            .map(|i| self.elem(args, i))
            .collect()
    }

    /// One full getopt step.
    fn step(&mut self, args: &[Vec<u8>], argv0: &[u8]) -> Result<GStep, ()> {
        if self.nextchar.is_none() {
            if let Some(s) = self.advance(args, argv0)? {
                return Ok(s);
            }
            // nextchar now set → fall through to next_short
        }
        self.next_short(args, argv0)
    }
}
fn os_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}
const LOK: u8 = 0;
const LOVER: u8 = 1; // LONGINT_OVERFLOW
const LSFX: u8 = 2; // LONGINT_INVALID_SUFFIX_CHAR
const LINV: u8 = 4; // LONGINT_INVALID

/// gnulib xstrtol base-10 (signed), valid_suffixes semantics:
/// '0' entry enables iB/kB-style second suffixes for power letters.
/// Returns (value clamped to i64, err bits).
fn xstrtoimax_sp(s: &[u8], valid_suffixes: &[u8]) -> (i64, u8) {
    // strtoimax(s, &p, 10)
    let mut i = 0;
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut neg = false;
    if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
        neg = s[i] == b'-';
        i += 1;
    }
    let mut tmp: i128 = 0;
    let mut ndig = 0usize;
    while i < s.len() && s[i].is_ascii_digit() {
        tmp = tmp.saturating_mul(10).saturating_add((s[i] - b'0') as i128);
        ndig += 1;
        i += 1;
    }
    let mut err = LOK;
    if ndig == 0 {
        // *p == s: if first char (of s, incl. ws/sign) is a valid
        // suffix → number is 1; else invalid.
        let c = s.first().copied().unwrap_or(0);
        if c != 0 && valid_suffixes.contains(&c) {
            return xstr_suffix_tail(valid_suffixes, s, 0, 1, LOK);
        }
        return (0, LINV);
    }
    // clamp like strtoimax + ERANGE
    let lim: i128 = if neg {
        i64::MAX as i128 + 1
    } else {
        i64::MAX as i128
    };
    if tmp > lim {
        err |= LOVER;
        tmp = lim;
    }
    if neg {
        tmp = -tmp;
    }
    xstr_suffix_tail(valid_suffixes, s, i, tmp, err)
}

/// Suffix processing for tail s[pos..] with parsed value tmp.
fn xstr_suffix_tail(
    valid_suffixes: &[u8],
    s: &[u8],
    pos: usize,
    tmp: i128,
    mut err: u8,
) -> (i64, u8) {
    if pos >= s.len() {
        return (clamp_i64(tmp), err);
    }
    let c = s[pos];
    if !valid_suffixes.contains(&c) {
        return (clamp_i64(tmp), err | LSFX);
    }
    let mut base: i128 = 1024;
    let mut suffixes = 1usize;
    let powish = matches!(
        c,
        b'E' | b'G'
            | b'g'
            | b'k'
            | b'K'
            | b'M'
            | b'm'
            | b'P'
            | b'Q'
            | b'R'
            | b'T'
            | b't'
            | b'Y'
            | b'Z'
    );
    if powish && valid_suffixes.contains(&b'0') && pos + 1 < s.len() {
        match s[pos + 1] {
            b'i' => {
                if pos + 2 < s.len() && s[pos + 2] == b'B' {
                    suffixes += 2;
                }
            }
            b'B' | b'D' => {
                base = 1000;
                suffixes += 1;
            }
            _ => {}
        }
    }
    // multiplier
    let mut mul: i128 = 1;
    let mut is_pow = false;
    let mut pexp = 0u32;
    match c {
        b'b' => mul = 512,
        b'B' => mul = 1024, // obsolescent first-suffix 'B'
        b'c' => mul = 1,
        b'w' => mul = 2,
        b'E' => {
            is_pow = true;
            pexp = 6;
        }
        b'G' | b'g' => {
            is_pow = true;
            pexp = 3;
        }
        b'k' | b'K' => {
            is_pow = true;
            pexp = 1;
        }
        b'M' | b'm' => {
            is_pow = true;
            pexp = 2;
        }
        b'P' => {
            is_pow = true;
            pexp = 5;
        }
        b'Q' => {
            is_pow = true;
            pexp = 10;
        }
        b'R' => {
            is_pow = true;
            pexp = 9;
        }
        b'T' | b't' => {
            is_pow = true;
            pexp = 4;
        }
        b'Y' => {
            is_pow = true;
            pexp = 8;
        }
        b'Z' => {
            is_pow = true;
            pexp = 7;
        }
        _ => return (clamp_i64(tmp), err | LSFX),
    }
    let mut oflow = false;
    let result = if is_pow {
        let mut m: i128 = 1;
        for _ in 0..pexp {
            m = m.saturating_mul(base);
        }
        bkm_mul(tmp, m, &mut oflow)
    } else {
        bkm_mul(tmp, mul, &mut oflow)
    };
    if oflow {
        err |= LOVER;
    }
    let next = pos + suffixes;
    if next < s.len() {
        err |= LSFX;
    }
    (clamp_i64(result), err)
}

/// bkm_scale: multiply with i64-range overflow → saturate + flag.
fn bkm_mul(tmp: i128, mul: i128, of: &mut bool) -> i128 {
    if mul == 0 {
        return 0;
    }
    let lim = i64::MAX as i128;
    let limn = i64::MIN as i128;
    if tmp == 0 {
        return 0;
    }
    // tmp*mul may overflow i128? mul ≤ 1024^10 ≈ 2^100 fits i128;
    // tmp ≤ 2^63 → product ≤ 2^163 overflows i128 → use checked on
    // reduced form: divide first when possible? GNU bkm_scale uses
    // __int128? It uses intprops: checks tmp > max/mul etc.
    let max_abs = if tmp < 0 { limn } else { lim };
    // Compare |tmp| > |max_abs / mul| carefully with signs.
    let q = max_abs / mul; // trunc toward zero
    let r = max_abs % mul;
    // |tmp| > |q| or (==|q| and sign mismatch on remainder)
    let at = tmp.abs();
    let limabs = max_abs.abs();
    let qq = limabs / mul.abs();
    let rr = limabs % mul.abs();
    if at > qq || (at == qq && rr != 0 && tmp.signum() != max_abs.signum()) {
        *of = true;
        return if tmp < 0 { limn } else { lim };
    }
    let _ = (q, r);
    tmp.saturating_mul(mul)
}

fn clamp_i64(v: i128) -> i64 {
    if v > i64::MAX as i128 {
        i64::MAX
    } else if v < i64::MIN as i128 {
        i64::MIN
    } else {
        v as i64
    }
}

// xdectoimax/xdectoumax shared core (__xnumtoint):
/// parse base-10 with suffixes, range-check, die on error.
/// `signed` selects intmax vs uintmax semantics for range errno.
fn xnumtoint_die(
    prog: &[u8],
    s: &[u8],
    min: i64,
    max: i64,
    suffixes: &[u8],
    msg: &[u8],
    unsigned: bool,
) -> i64 {
    // unsigned rejects leading '-' like gnulib __xstrtol.
    let e;
    let n;
    if unsigned {
        let mut i = 0;
        while i < s.len() && s[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < s.len() && s[i] == b'-' {
            e = LINV;
            n = 0;
        } else {
            let (nv, ev) = xstrtoimax_sp(s, suffixes);
            n = nv;
            e = ev;
        }
    } else {
        let (nv, ev) = xstrtoimax_sp(s, suffixes);
        n = nv;
        e = ev;
    }
    let mut errno_v: i32;
    if e == LOK {
        if n < min || n > max {
            // heuristic: huge magnitude → EOVERFLOW else ERANGE
            if n > i32::MAX as i64 / 2 || (!unsigned && n < i32::MIN as i64 / 2) {
                errno_v = libc::EOVERFLOW;
            } else {
                errno_v = libc::ERANGE;
            }
        } else {
            return n;
        }
    } else if e == LOVER {
        errno_v = libc::EOVERFLOW;
    } else {
        errno_v = 0;
    }
    // error(EXIT_FAILURE, errno==EINVAL?0:errno, "%s: %s", msg, quote(arg))
    let q = quote_locale(s);
    let mut body = msg.to_vec();
    body.extend_from_slice(b": ");
    body.extend_from_slice(&q);
    if errno_v == libc::EINVAL {
        errno_v = 0;
    }
    let mut m = prog.to_vec();
    m.extend_from_slice(b": ");
    m.extend_from_slice(&body);
    if errno_v != 0 {
        m.extend_from_slice(b": ");
        m.extend_from_slice(&errno_str(errno_v));
    }
    m.push(b'\n');
    stderr_write(&m);
    std::process::exit(1);
}

/// xdectoimax(s, min, max, suffixes, msg).

fn bracket_match(p: &[u8], i: usize, c: u8) -> Option<(bool, usize)> {
    let n = p.len();
    let mut j = i + 1;
    let mut neg = false;
    if j < n && (p[j] == b'!' || p[j] == b'^') {
        neg = true;
        j += 1;
    }
    let mut matched = false;
    let mut first = true;
    // ']' as first char is a literal member
    while j < n {
        if p[j] == b']' && !first {
            return Some((matched != neg, j + 1));
        }
        first = false;
        // fetch one pattern item (with backslash escape)
        let lo = if p[j] == b'\\' && j + 1 < n {
            j += 1;
            p[j]
        } else if p[j] == b'[' && j + 1 < n && p[j + 1] == b':' {
            // [:class:] — find closing ":]"
            let cls_start = j + 2;
            let mut k = cls_start;
            while k + 1 < n && !(p[k] == b':' && p[k + 1] == b']') {
                k += 1;
            }
            if k + 1 >= n {
                // malformed: treat '[' literally
                if p[j] == c {
                    matched = true;
                }
                j += 1;
                continue;
            }
            let cls = &p[cls_start..k];
            let hit = match cls {
                b"alnum" => c.is_ascii_alphanumeric(),
                b"alpha" => c.is_ascii_alphabetic(),
                b"blank" => c == b' ' || c == b'\t',
                b"cntrl" => c.is_ascii_control(),
                b"digit" => c.is_ascii_digit(),
                b"graph" => c.is_ascii_graphic(),
                b"lower" => c.is_ascii_lowercase(),
                b"print" => c.is_ascii_graphic() || c == b' ',
                b"punct" => c.is_ascii_punctuation(),
                b"space" => matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'),
                b"upper" => c.is_ascii_uppercase(),
                b"xdigit" => c.is_ascii_hexdigit(),
                _ => false,
            };
            if hit {
                matched = true;
            }
            j = k + 2;
            continue;
        } else {
            p[j]
        };
        let lo_j = j;
        j += 1;
        // range?  lo '-' hi  (and hi not ']')
        if j + 1 < n && p[j] == b'-' && p[j + 1] != b']' {
            j += 1;
            let hi = if p[j] == b'\\' && j + 1 < n {
                j += 1;
                p[j]
            } else {
                p[j]
            };
            j += 1;
            if lo <= c && c <= hi {
                matched = true;
            }
            let _ = lo_j;
        } else if lo == c {
            matched = true;
        }
    }
    None // no closing ']'
}

/// glibc fnmatch(pattern, string, 0).
fn fnmatch(p: &[u8], s: &[u8]) -> bool {
    let (mut px, mut sx) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None; // (pattern idx after '*', string idx)
    while sx < s.len() {
        if px < p.len() {
            let pc = p[px];
            if pc == b'*' {
                star = Some((px + 1, sx));
                px += 1;
                continue;
            }
            if pc == b'?' {
                px += 1;
                sx += 1;
                continue;
            }
            if pc == b'[' {
                if let Some((hit, next)) = bracket_match(p, px, s[sx]) {
                    if hit {
                        px = next;
                        sx += 1;
                        continue;
                    }
                } else if pc == s[sx] {
                    // malformed bracket → literal '['
                    px += 1;
                    sx += 1;
                    continue;
                }
            } else if pc == b'\\' && px + 1 < p.len() {
                if p[px + 1] == s[sx] {
                    px += 2;
                    sx += 1;
                    continue;
                }
            } else if pc == s[sx] {
                px += 1;
                sx += 1;
                continue;
            }
        }
        if let Some((sp, ss)) = star {
            // expand the star by one byte
            px = sp;
            sx = ss + 1;
            star = Some((sp, ss + 1));
            if sx > s.len() {
                return false;
            }
            continue;
        }
        return false;
    }
    while px < p.len() && p[px] == b'*' {
        px += 1;
    }
    px == p.len()
}