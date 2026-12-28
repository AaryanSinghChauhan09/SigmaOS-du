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
    /// getopt_long option index for long opts (-1 for short opts)
    oi: i32,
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
            let mut ambig_set = 0u32;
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
                return Ok(GStep::Opt(GOut {
                    c: b'?' as i32,
                    optarg: None,
                    oi: -1,
                }));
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
                return Ok(GStep::Opt(GOut {
                    c: b'?' as i32,
                    optarg: None,
                    oi: -1,
                }));
            }
        };

        // matched: consume element
        self.optind += 1;

        let optarg: Option<Vec<u8>>;
        if nameend < elem.len() {
            // '=' present
            if p.has_arg == 1 || p.has_arg == 2 {
                optarg = Some(elem[nameend + 1..].to_vec());
            } else {
                let mut m = argv0.to_vec();
                m.extend_from_slice(b": option '--");
                m.extend_from_slice(p.name);
                m.extend_from_slice(b"' doesn't allow an argument\n");
                stderr_write(&m);
                return Ok(GStep::Opt(GOut {
                    c: b'?' as i32,
                    optarg: None,
                    oi: -1,
                }));
            }
        } else if p.has_arg == 2 {
            // optional_argument: no '=' → no optarg, don't consume next
            optarg = None;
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
                return Ok(GStep::Opt(GOut {
                    c: b'?' as i32,
                    optarg: None,
                    oi: -1,
                }));
            }
        } else {
            optarg = None;
        }

        let oi = self
            .longopts
            .iter()
            .position(|q| std::ptr::eq(q, p))
            .map(|i| i as i32)
            .unwrap_or(-1);
        Ok(GStep::Opt(GOut {
            c: p.val,
            optarg,
            oi,
        }))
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
            return Ok(GStep::Opt(GOut {
                c: b'?' as i32,
                optarg: None,
                oi: -1,
            }));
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
                    oi: -1,
                }))
            }
            2 => Ok(GStep::Opt(GOut {
                c: c as i32,
                optarg: None,
                oi: -1,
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
                    return Ok(GStep::Opt(GOut {
                        c: b'?' as i32,
                        optarg: None,
                        oi: -1,
                    }));
                };
                Ok(GStep::Opt(GOut {
                    c: c as i32,
                    optarg: Some(optarg),
                    oi: -1,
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
// ==================================================================
// lib/human.c — human_readable + human_options (block-size parsing)
// ==================================================================

const HUMAN_CEILING: i32 = 0;
const HUMAN_ROUND_TO_NEAREST: i32 = 1;
const HUMAN_FLOOR: i32 = 2;
const HUMAN_GROUP_DIGITS: i32 = 4;
const HUMAN_SUPPRESS_POINT_ZERO: i32 = 8;
const HUMAN_AUTOSCALE: i32 = 16;
const HUMAN_BASE_1024: i32 = 32;
const HUMAN_SPACE_BEFORE_UNIT: i32 = 64;
const HUMAN_SI: i32 = 128;
const HUMAN_B: i32 = 256;

const POWER_LETTER: &[u8] = b"\0KMGTPEZYRQ";

fn dec_point() -> &'static [u8] {
    // localeconv()->decimal_point; C locale "." — nl_langinfo not needed
    // for the locales du tests run under, but honor LC_NUMERIC via
    // libc localeconv for fidelity.
    unsafe {
        let l = libc::localeconv();
        if !l.is_null() && !(*l).decimal_point.is_null() {
            let p = std::ffi::CStr::from_ptr((*l).decimal_point).to_bytes();
            if !p.is_empty() && p.len() <= 8 {
                // leak a tiny static copy (process-lifetime, fine)
                let v: &'static [u8] = Box::leak(p.to_vec().into_boxed_slice());
                return v;
            }
        }
    }
    b"."
}

/// human_readable(n, buf, opts, from_block_size, to_block_size).
/// n is in from_block_size units; result string in to_block_size units.
pub fn human_readable(n: u64, opts: i32, from_bs: u64, to_bs: u64) -> Vec<u8> {
    let inexact_style = opts & (HUMAN_ROUND_TO_NEAREST | HUMAN_FLOOR | HUMAN_CEILING);
    let base: u64 = if opts & HUMAN_BASE_1024 != 0 {
        1024
    } else {
        1000
    };
    let exponent_max = (POWER_LETTER.len() - 1) as i32;
    let dp = dec_point();
    let dp_len = dp.len();

    // Integer-arithmetic eligibility (same conditions as C).
    let int_path = if to_bs <= from_bs {
        from_bs % to_bs == 0
            && (from_bs / to_bs)
                .checked_mul(n)
                .is_some_and(|v| v / (from_bs / to_bs) == n)
    } else {
        from_bs != 0 && to_bs % from_bs == 0
    };

    let mut exponent: i32 = -1;
    // (digits_string_without_suffix, integerlim_offset_in_digits)
    let mut frac_tenths: Option<u8> = None;

    let int_digits: Option<(Vec<u8>, usize)> = if int_path {
        let mut amt: u64;
        let mut tenths: i64;
        let mut rounding: i64;
        if to_bs <= from_bs {
            let mult = from_bs / to_bs;
            amt = n * mult;
            tenths = 0;
            rounding = 0;
        } else {
            let div = to_bs / from_bs;
            let r10 = (n % div) * 10;
            let r2 = (r10 % div) * 2;
            amt = n / div;
            tenths = (r10 / div) as i64;
            rounding = if (r2 as i64) < div as i64 {
                i64::from(r2 > 0)
            } else {
                2 + i64::from((div as i64) < r2 as i64)
            };
        }

        if opts & HUMAN_AUTOSCALE != 0 {
            exponent = 0;
            if base <= amt {
                loop {
                    let r10 = (amt % base) * 10 + tenths as u64;
                    let r2 = (r10 % base) * 2 + ((rounding >> 1) as u64);
                    amt /= base;
                    tenths = (r10 / base) as i64;
                    rounding = if (r2 as i64) < base as i64 {
                        i64::from(r2 as i64 + rounding != 0)
                    } else {
                        2 + i64::from((r2 as i64) < (r2 as i64 + rounding))
                    };
                    exponent += 1;
                    if !(base <= amt) || exponent >= exponent_max {
                        break;
                    }
                }
                if amt < 10 {
                    let bump = if inexact_style == HUMAN_ROUND_TO_NEAREST {
                        2 < rounding + (tenths & 1)
                    } else {
                        inexact_style == HUMAN_CEILING && 0 < rounding
                    };
                    if bump {
                        tenths += 1;
                        rounding = 0;
                        if tenths == 10 {
                            amt += 1;
                            tenths = 0;
                        }
                    }
                    if amt < 10 && (tenths != 0 || opts & HUMAN_SUPPRESS_POINT_ZERO == 0) {
                        frac_tenths = Some(tenths as u8);
                        tenths = 0;
                        rounding = 0;
                    }
                }
            }
        }

        if inexact_style == HUMAN_ROUND_TO_NEAREST {
            if 5 < tenths + i64::from(rounding + (amt & 1) as i64 > 0) {
                amt += 1;
                if opts & HUMAN_AUTOSCALE != 0 && amt == base && exponent < exponent_max {
                    exponent += 1;
                    if opts & HUMAN_SUPPRESS_POINT_ZERO == 0 {
                        frac_tenths = Some(0);
                    }
                    amt = 1;
                }
            }
        } else if inexact_style == HUMAN_CEILING && 0 < tenths + rounding {
            amt += 1;
            if opts & HUMAN_AUTOSCALE != 0 && amt == base && exponent < exponent_max {
                exponent += 1;
                if opts & HUMAN_SUPPRESS_POINT_ZERO == 0 {
                    frac_tenths = Some(0);
                }
                amt = 1;
            }
        } else if inexact_style == HUMAN_FLOOR {
            // floor: nothing (values already truncated)
        }

        let mut ds = Vec::new();
        let mut a = amt;
        loop {
            ds.push(b'0' + (a % 10) as u8);
            a /= 10;
            if a == 0 {
                break;
            }
        }
        ds.reverse();
        // integerlim = end of integer digits (before any .tenths)
        let int_digits_len = ds.len();
        if let Some(t) = frac_tenths {
            ds.extend_from_slice(dp);
            ds.push(b'0' + t);
        }
        Some((ds, int_digits_len))
    } else {
        // Float path (long double ≈ f64; GNU notes it can be slightly off).
        let damt = n as f64 * (from_bs as f64 / to_bs as f64);
        let adjust = |v: f64| -> f64 {
            if inexact_style != HUMAN_ROUND_TO_NEAREST && (v as u128) < u64::MAX as u128 {
                let u = v as u64;
                let fv = u as f64;
                if inexact_style == HUMAN_CEILING && (u as f64) != v {
                    return (u + 1) as f64;
                }
                let _ = fv;
            }
            v
        };
        let s: String;
        if opts & HUMAN_AUTOSCALE == 0 {
            s = format!("{:.0}", adjust(damt));
            exponent = -1;
        } else {
            let mut e = 1.0f64;
            exponent = 0;
            loop {
                e *= base as f64;
                exponent += 1;
                if e * base as f64 > damt || exponent >= exponent_max {
                    break;
                }
            }
            let v = damt / e;
            let mut cand = format!("{:.1}", adjust(v));
            let nonintegerlen = dp_len + 1;
            // strlen(buf) in bytes; our formats are ASCII.
            let buflen = cand.len();
            if 1 + nonintegerlen + usize::from(opts & HUMAN_BASE_1024 == 0) < buflen
                || (opts & HUMAN_SUPPRESS_POINT_ZERO != 0 && cand.as_bytes().last() == Some(&b'0'))
            {
                cand = format!("{:.0}", adjust(v * 10.0) / 10.0);
            }
            s = cand;
        }
        let b = s.into_bytes();
        // integerlim = len - nonintegerlen; nonintegerlen = dp_len+1 if a
        // decimal point is present in the emitted string.
        let nonint = if b.windows(dp_len).any(|w| w == dp) {
            dp_len + 1
        } else {
            0
        };
        let int_len = b.len() - nonint;
        Some((b, int_len))
    };

    // Suffix assembly.
    let mut out: Vec<u8> = Vec::new();
    if opts & HUMAN_SI != 0 {
        if exponent < 0 {
            // exponent = ceil-ish log_base(to_block_size)
            exponent = 0;
            let mut power: u64 = 1;
            while power < to_bs {
                power = power.saturating_mul(base);
                exponent += 1;
                if exponent == exponent_max {
                    break;
                }
            }
        }
        let exp_u = exponent.max(0) as usize;
        if (exponent != 0 || opts & HUMAN_B != 0) && opts & HUMAN_SPACE_BEFORE_UNIT != 0 {
            out.push(b' ');
        }
        if exponent != 0 {
            out.push(if opts & HUMAN_BASE_1024 == 0 && exponent == 1 {
                b'k'
            } else {
                POWER_LETTER[exp_u]
            });
        }
        if opts & HUMAN_B != 0 {
            if opts & HUMAN_BASE_1024 != 0 && exponent != 0 {
                out.push(b'i');
            }
            out.push(b'B');
        }
    }

    let (digits, int_len) = int_digits.unwrap();
    // Grouping is only applied when human_group_digits; du never sets it,
    // but honor it for completeness (C locale → grouping empty anyway).
    if opts & HUMAN_GROUP_DIGITS != 0 {
        // locale grouping; C locale has none → copy through.
    }
    let mut res = digits[..int_len].to_vec();
    res.extend_from_slice(&digits[int_len..]);
    res.extend_from_slice(&out);
    res
}

const BLOCK_SIZE_ARGS: &[&[u8]] = &[b"human-readable", b"si"];
const BLOCK_SIZE_OPTS: &[i32] = &[
    HUMAN_AUTOSCALE | HUMAN_SI | HUMAN_BASE_1024,
    HUMAN_AUTOSCALE | HUMAN_SI,
];

fn default_block_size() -> u64 {
    if std::env::var_os("POSIXLY_CORRECT").is_some() {
        512
    } else {
        1024
    }
}

/// humblock(): parse a block-size spec. Returns (err_bits, opts, block_size).
fn humblock(spec: Option<&[u8]>) -> (u8, i32, u64) {
    let mut opts = 0i32;
    let spec_owned;
    let mut spec = match spec {
        Some(s) => s,
        None => {
            if let Some(v) = std::env::var_os("BLOCK_SIZE") {
                spec_owned = os_bytes(&v);
                &spec_owned
            } else if let Some(v) = std::env::var_os("BLOCKSIZE") {
                spec_owned = os_bytes(&v);
                &spec_owned
            } else {
                return (LOK, 0, default_block_size());
            }
        }
    };
    if spec.first() == Some(&b'\'') {
        opts |= HUMAN_GROUP_DIGITS;
        spec = &spec[1..];
    }
    // ARGMATCH over block_size_args.
    let mut matched: Option<usize> = None;
    let mut ambig = false;
    for (i, a) in BLOCK_SIZE_ARGS.iter().enumerate() {
        if *a == spec {
            matched = Some(i);
            ambig = false;
            break;
        }
    }
    if matched.is_none() {
        for (i, a) in BLOCK_SIZE_ARGS.iter().enumerate() {
            if a.len() >= spec.len() && a.starts_with(spec) {
                match matched {
                    None => matched = Some(i),
                    Some(_) => ambig = true,
                }
            }
        }
    }
    if !ambig {
        if let Some(i) = matched {
            opts |= BLOCK_SIZE_OPTS[i];
            return (LOK, opts, 1);
        }
    }
    // xstrtoumax with "eEgGkKmMpPtTyYzZ0" — need endptr for the
    // pure-suffix SI detection below.
    let (v, err, ptr) = xstrtoumax_ptr(spec, b"eEgGkKmMpPtTyYzZ0");
    if err != LOK {
        // GNU: *block_size keeps xstrtoumax's parsed value (0 only
        // when nothing parsed), so human_options preserves the
        // LONGINT_* error except for the zero case.
        return (err, 0, v);
    }
    // GNU: for (; !isdigit(*spec); spec++) if (spec == ptr) {...}
    // The loop only reaches ptr when every consumed char was a
    // non-digit (pure suffix spec like "kB", "kiB", "K", "M").
    let mut pos = 0usize;
    loop {
        let c = if pos < spec.len() { spec[pos] } else { 0 };
        if c.is_ascii_digit() {
            break;
        }
        if pos == ptr {
            opts |= HUMAN_SI;
            let last = spec[ptr - 1];
            if last == b'B' {
                opts |= HUMAN_B;
            }
            if last != b'B' || (ptr >= 2 && spec[ptr - 2] == b'i') {
                opts |= HUMAN_BASE_1024;
            }
            break;
        }
        pos += 1;
    }
    (LOK, opts, v)
}

/// human_options(spec, opts, block_size) — wrapper applying the
/// block_size==0 → default + LONGINT_INVALID rule.
pub fn human_options(spec: Option<&[u8]>) -> (u8, i32, u64) {
    let (e, opts, bs) = humblock(spec);
    if bs == 0 {
        return (LINV, 0, default_block_size());
    }
    (e, opts, bs)
}

// ==================================================================
// xstrtol unsigned/signed variants returning endptr (for humblock and
// du's -d/-t/-B argument parsing).
// ==================================================================

/// strtoumax base-10 prefix: returns (value, digits_end_pos).
fn strtoumax_prefix(s: &[u8]) -> (u128, usize, u8) {
    let mut i = 0;
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        i += 1;
    }
    let mut v: u128 = 0;
    let mut of = false;
    while i < s.len() && s[i].is_ascii_digit() {
        v = v.saturating_mul(10).saturating_add((s[i] - b'0') as u128);
        if v > u64::MAX as u128 {
            of = true;
        }
        i += 1;
    }
    (v, i, if of { LOVER } else { LOK })
}

/// xstrtoumax: (value, err, endpos). valid_suffixes "...0" enables
/// iB/kB/D second-suffix forms.
fn xstrtoumax_ptr(s: &[u8], valid: &[u8]) -> (u64, u8, usize) {
    // __xstrtol unsigned path: '-' after whitespace → LONGINT_INVALID
    // with endptr = nptr (start).
    {
        let mut i = 0;
        while i < s.len() && s[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < s.len() && s[i] == b'-' {
            return (0, LINV, 0);
        }
    }
    let (mut v, pos, mut err) = strtoumax_prefix(s);
    if pos == 0 || (pos == s.len() && s[pos - 1].is_ascii_whitespace()) {
        // no conversion
    }
    // ndig==0 case: check first char (of s incl. ws/sign skip? C uses
    // *p==s → endptr at start; but suffix check uses s[0]? gnulib:
    // if (*p == s) { if valid_suffix contains *s → tmp=1, p=s } — uses
    // first char of ORIGINAL s.
    let first = s.first().copied().unwrap_or(0);
    let had_digits = {
        // recompute: digits were consumed iff pos>0 and the char before
        // pos region contained a digit — simpler: rescan
        let mut i = 0;
        while i < s.len() && s[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
            i += 1;
        }
        i < s.len() && s[i].is_ascii_digit()
    };
    if !had_digits {
        if first != 0 && valid.contains(&first) {
            // number = 1, suffix at pos 0
            return xstrtoumax_suffix(valid, s, 0, 1, LOK);
        }
        return (0, LINV, 0);
    }
    if v > u64::MAX as u128 {
        err |= LOVER;
        v = u64::MAX as u128;
    }
    xstrtoumax_suffix(valid, s, pos, v as u64, err)
}

fn xstrtoumax_suffix(
    valid: &[u8],
    s: &[u8],
    pos: usize,
    mut tmp: u64,
    mut err: u8,
) -> (u64, u8, usize) {
    if pos >= s.len() {
        return (tmp, err, pos);
    }
    let c = s[pos];
    if !valid.contains(&c) {
        return (tmp, err | LSFX, pos);
    }
    let mut base: u128 = 1024;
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
    if powish && valid.contains(&b'0') && pos + 1 < s.len() {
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
    let (mul, is_pow, pexp) = match c {
        b'b' => (512u128, false, 0u32),
        b'B' => (1024, false, 0),
        b'c' => (1, false, 0),
        b'w' => (2, false, 0),
        b'E' => (0, true, 6),
        b'G' | b'g' => (0, true, 3),
        b'k' | b'K' => (0, true, 1),
        b'M' | b'm' => (0, true, 2),
        b'P' => (0, true, 5),
        b'Q' => (0, true, 10),
        b'R' => (0, true, 9),
        b'T' | b't' => (0, true, 4),
        b'Y' => (0, true, 8),
        b'Z' => (0, true, 7),
        _ => return (tmp, err | LSFX, pos),
    };
    let mut m: u128 = if is_pow {
        let mut r: u128 = 1;
        for _ in 0..pexp {
            r = r.saturating_mul(base);
        }
        r
    } else {
        mul
    };
    let _ = &mut m;
    // overflow-checked multiply like bkm_scale (unsigned → u64 max)
    let prod = (tmp as u128).saturating_mul(if is_pow {
        let mut r: u128 = 1;
        for _ in 0..pexp {
            r = r.saturating_mul(base);
        }
        r
    } else {
        mul
    });
    if prod > u64::MAX as u128 {
        err |= LOVER;
        tmp = u64::MAX;
    } else {
        tmp = prod as u64;
    }
    let next = pos + suffixes;
    if next < s.len() {
        err |= LSFX;
    }
    (tmp, err, next)
}

/// xstrtoimax with base 0 (strtoimax auto-base: 0x hex, 0 octal,
/// else decimal) — used by du's -d/-t. Returns (value, err).
fn xstrtoimax_b0(s: &[u8], valid_suffixes: &[u8]) -> (i64, u8) {
    let mut i = 0;
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut neg = false;
    if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
        neg = s[i] == b'-';
        i += 1;
    }
    // base detection like strtol base 0
    let (base, mut j) = {
        let mut b = 10u32;
        let mut k = i;
        if k < s.len() && s[k] == b'0' {
            if k + 2 < s.len()
                && (s[k + 1] == b'x' || s[k + 1] == b'X')
                && s[k + 2].is_ascii_hexdigit()
            {
                b = 16;
                k += 2;
            } else {
                // leading '0' → octal (strtol base-0 rule); '8'/'9'
                // then simply terminate the digit scan.
                b = 8;
            }
        }
        (b, k)
    };
    let mut tmp: i128 = 0;
    let mut ndig = 0usize;
    let dig = |c: u8, b: u32| -> Option<u32> {
        let d = match c {
            b'0'..=b'9' => (c - b'0') as u32,
            b'a'..=b'f' if b == 16 => (c - b'a' + 10) as u32,
            b'A'..=b'F' if b == 16 => (c - b'A' + 10) as u32,
            _ => return None,
        };
        if d < b {
            Some(d)
        } else {
            None
        }
    };
    while j < s.len() {
        match dig(s[j], base) {
            Some(d) => {
                tmp = tmp.saturating_mul(base as i128).saturating_add(d as i128);
                ndig += 1;
                j += 1;
            }
            None => break,
        }
    }
    let mut err = LOK;
    if ndig == 0 {
        let c = s.first().copied().unwrap_or(0);
        if c != 0 && valid_suffixes.contains(&c) {
            return xstr_suffix_tail(valid_suffixes, s, 0, 1, LOK);
        }
        return (0, LINV);
    }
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
    xstr_suffix_tail(valid_suffixes, s, j, tmp, err)
}

// ==================================================================
// lib/exclude.c — pattern exclusion (du uses EXCLUDE_WILDCARDS only)
// ==================================================================

const EXCLUDE_ANCHORED: i32 = 1 << 30;
const EXCLUDE_INCLUDE: i32 = 1 << 29;
const EXCLUDE_WILDCARDS: i32 = 1 << 28;
const EXCLUDE_REGEX: i32 = 1 << 27;

const FNM_NOESCAPE: i32 = 1;
const FNM_LEADING_DIR: i32 = 8;
const FNM_CASEFOLD: i32 = 16;

#[derive(Clone)]
struct PatOpts {
    options: i32,
    pattern: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
enum ExclType {
    Hash,
    Pattern,
}

struct ExclSeg {
    next: Option<Box<ExclSeg>>,
    typ: ExclType,
    options: i32,
    // hash: set of literal patterns; pattern: list of patopts
    table: Vec<Vec<u8>>,
    pats: Vec<PatOpts>,
}

pub struct Exclude {
    head: Option<Box<ExclSeg>>,
}

impl Exclude {
    pub fn new() -> Self {
        Exclude { head: None }
    }
}

impl Default for Exclude {
    fn default() -> Self {
        Self::new()
    }
}

/// fnmatch_pattern_has_wildcards for EXCLUDE_WILDCARDS (no regex).
fn pattern_has_wildcards(pat: &[u8]) -> bool {
    let mut i = 0;
    while i < pat.len() {
        match pat[i] {
            b'*' | b'?' | b'[' => return true,
            b'\\' => {
                // FNM_NOESCAPE not set → skip escaped char
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// unescape_pattern: remove backslash escapes (FNM_NOESCAPE unset,
/// EXCLUDE_WILDCARDS set → (WILDCARDS|NOESCAPE)==WILDCARDS true).
fn unescape_pattern(s: &mut Vec<u8>) {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() {
            out.push(s[i + 1]);
            i += 2;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    *s = out;
}

fn new_seg(ex: &mut Exclude, typ: ExclType, options: i32) {
    let seg = Box::new(ExclSeg {
        next: ex.head.take(),
        typ,
        options,
        table: Vec::new(),
        pats: Vec::new(),
    });
    ex.head = Some(seg);
}

/// add_exclude(ex, pattern, options).
pub fn add_exclude(ex: &mut Exclude, pattern: &[u8], options: i32) {
    if options & (EXCLUDE_REGEX | EXCLUDE_WILDCARDS) != 0 && pattern_has_wildcards(pattern) {
        // pattern segment (same include-ness as head)
        let same = ex.head.as_ref().is_some_and(|h| {
            h.typ == ExclType::Pattern
                && (h.options & EXCLUDE_INCLUDE) == (options & EXCLUDE_INCLUDE)
        });
        if !same {
            new_seg(ex, ExclType::Pattern, options);
        }
        let h = ex.head.as_mut().unwrap();
        h.pats.push(PatOpts {
            options,
            pattern: pattern.to_vec(),
        });
    } else {
        // hash segment
        let flags = EXCLUDE_INCLUDE | EXCLUDE_ANCHORED | FNM_LEADING_DIR | FNM_CASEFOLD;
        let same = ex
            .head
            .as_ref()
            .is_some_and(|h| h.typ == ExclType::Hash && (h.options & flags) == (options & flags));
        if !same {
            new_seg(ex, ExclType::Hash, options);
        }
        let mut s = pattern.to_vec();
        if (options & (EXCLUDE_WILDCARDS | FNM_NOESCAPE)) == EXCLUDE_WILDCARDS {
            unescape_pattern(&mut s);
        }
        let h = ex.head.as_mut().unwrap();
        if !h.table.contains(&s) {
            h.table.push(s);
        }
    }
}

/// exclude_fnmatch: fnmatch (wildcards) or literal compare, then
/// non-anchored suffix retry after each '/'.
fn exclude_fnmatch(pattern: &[u8], f: &[u8], options: i32) -> bool {
    let anchored = options & EXCLUDE_ANCHORED != 0;
    let wild = options & EXCLUDE_WILDCARDS != 0;
    let matcher = |p: &[u8], s: &[u8]| -> bool {
        if wild {
            fnmatch(p, s)
        } else {
            // fnmatch_no_wildcards without LEADING_DIR/CASEFOLD → strcmp
            p == s
        }
    };
    let mut matched = matcher(pattern, f);
    if !anchored {
        // retry at each '/' + 1 (skipping '//' second char per GNU:
        // `*p == '/' && p[1] != '/'`)
        let mut i = 0;
        while i < f.len() && !matched {
            if f[i] == b'/' && i + 1 < f.len() && f[i + 1] != b'/' {
                matched = matcher(pattern, &f[i + 1..]);
            }
            i += 1;
        }
    }
    matched
}

/// file_name_matches for hash segments: try f and each '/' suffix
/// (non-anchored); FNM_LEADING_DIR strips trailing components.
fn file_name_matches(seg: &ExclSeg, f: &[u8]) -> bool {
    let options = seg.options;
    let leading_dir = options & FNM_LEADING_DIR != 0;
    let anchored = options & EXCLUDE_ANCHORED != 0;
    let mut cur: &[u8] = f;
    loop {
        // try cur and (if leading_dir) each parent prefix
        let mut buf: Vec<u8> = cur.to_vec();
        loop {
            if seg.table.contains(&buf) {
                return true;
            }
            if leading_dir {
                if let Some(pos) = buf.iter().rposition(|&c| c == b'/') {
                    buf.truncate(pos);
                    continue;
                }
            }
            break;
        }
        if anchored {
            break;
        }
        match cur.iter().position(|&c| c == b'/') {
            Some(i) => cur = &cur[i + 1..],
            None => break,
        }
    }
    false
}

fn file_pattern_matches(seg: &ExclSeg, f: &[u8]) -> bool {
    seg.pats
        .iter()
        .any(|p| exclude_fnmatch(&p.pattern, f, p.options))
}

/// excluded_file_name(ex, f) — segments scanned head→tail
pub fn excluded_file_name(ex: &Exclude, f: &[u8]) -> bool {
    // Segments scanned head→tail (reverse insertion order); first match
    // decides: return !(seg.options & EXCLUDE_INCLUDE). No match →
    // invert=true → return !(tail_seg.options & EXCLUDE_INCLUDE).
    let mut seg = ex.head.as_ref();
    let mut tail_options = 0i32;
    while let Some(s) = seg {
        tail_options = s.options;
        let hit = if s.typ == ExclType::Hash {
            file_name_matches(s, f)
        } else {
            file_pattern_matches(s, f)
        };
        if hit {
            return (s.options & EXCLUDE_INCLUDE) == 0;
        }
        match s.next.as_ref() {
            Some(n) => seg = Some(n),
            None => break,
        }
    }
    // no match
    (tail_options & EXCLUDE_INCLUDE) != 0
}

// ==================================================================
// lib/argv-iter.c — operand iteration (argv or NUL-separated stream)
// ==================================================================

pub enum AiErr {
    Eof,
    Read,
    Mem,
}

pub struct ArgvIter {
    /// argv mode: remaining operands; stream mode: buffered bytes
    argv: Vec<Vec<u8>>,
    stream: Option<Box<dyn std::io::Read>>,
    buf: Vec<u8>,
    pos: usize,
    /// record number (1-based) for diagnostics
    n: usize,
}

impl ArgvIter {
    pub fn from_argv(files: &[Vec<u8>]) -> Self {
        ArgvIter {
            argv: files.to_vec(),
            stream: None,
            buf: Vec::new(),
            pos: 0,
            n: 0,
        }
    }

    /// argv_iter_init_stream(stdin) — NUL-separated names.
    pub fn from_stream(f: std::fs::File) -> Self {
        ArgvIter {
            argv: Vec::new(),
            stream: Some(Box::new(f)),
            buf: Vec::new(),
            pos: 0,
            n: 0,
        }
    }

    /// argv_iter on fd 0 (GNU uses stdin FILE* — shared offset).
    pub fn from_stdin() -> Self {
        ArgvIter {
            argv: Vec::new(),
            stream: Some(Box::new(std::io::stdin())),
            buf: Vec::new(),
            pos: 0,
            n: 0,
        }
    }

    /// argv_iter_n_args: number of args returned so far.
    pub fn n_args(&self) -> usize {
        self.n
    }

    /// argv_iter(): next name or (err). Returns owned bytes.
    pub fn next_name(&mut self) -> Result<Option<Vec<u8>>, AiErr> {
        if self.stream.is_none() {
            if self.pos >= self.argv.len() {
                return Ok(None);
            }
            self.n += 1;
            let v = self.argv[self.pos].clone();
            self.pos += 1;
            return Ok(Some(v));
        }
        // stream mode: NUL-separated
        loop {
            if let Some(z) = self.buf[self.pos..].iter().position(|&c| c == 0) {
                let end = self.pos + z;
                let v = self.buf[self.pos..end].to_vec();
                self.pos = end + 1;
                self.n += 1;
                return Ok(Some(v));
            }
            // need more data
            let mut chunk = [0u8; 8192];
            use std::io::Read;
            let f = self.stream.as_mut().unwrap();
            match f.read(&mut chunk) {
                Ok(0) => {
                    if self.pos < self.buf.len() {
                        // trailing bytes without NUL: gnulib treats the
                        // final unterminated record as an arg too? Check:
                        // argv-iter returns remaining buffer as last arg.
                        let v = self.buf[self.pos..].to_vec();
                        self.pos = self.buf.len();
                        self.n += 1;
                        return Ok(Some(v));
                    }
                    return Ok(None);
                }
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(AiErr::Read),
            }
        }
    }
}

/// add_exclude_file: read patterns (one per line) from a file and
/// add_exclude each with EXCLUDE_WILDCARDS. Returns Err(errno) on
/// open/read failure like GNU (fopen failure → errno).
pub fn add_exclude_file(
    ex: &mut Exclude,
    path: &[u8],
    options: i32,
    line_end: u8,
) -> Result<(), i32> {
    use std::os::unix::ffi::OsStrExt;
    // exclude.c: file_name "-" reads patterns from stdin.
    let data = if path == b"-" {
        use std::io::Read;
        let mut d = Vec::new();
        match std::io::stdin().read_to_end(&mut d) {
            Ok(_) => d,
            Err(e) => return Err(e.raw_os_error().unwrap_or(0)),
        }
    } else {
        match std::fs::read(std::path::Path::new(std::ffi::OsStr::from_bytes(path))) {
            Ok(d) => d,
            Err(e) => return Err(e.raw_os_error().unwrap_or(0)),
        }
    };
    // GNU reads via fread into buffer, splits on line_end; a trailing
    // partial line (no terminator) is still processed.
    let mut start = 0;
    for i in 0..=data.len() {
        if i == data.len() || data[i] == line_end {
            if i > start {
                add_exclude(ex, &data[start..i], options);
            }
            start = i + 1;
        }
    }
    Ok(())
}

// ==================================================================
// mountlist.c subset — remote/dummy classification + mount table
// ==================================================================

/// me_remote: remote filesystem detection (mountlist.c ME_REMOTE_0
/// list + ':' in devname + '//' smb/cifs + '-hosts' suffix).
fn mount_is_remote(fstype: &[u8], devname: &[u8]) -> bool {
    // devname contains ':' → remote (nfs, sshfs, etc.)
    if devname.contains(&b':') {
        return true;
    }
    // "//" + smbfs/smb3/cifs
    if devname.starts_with(b"//") && matches!(fstype, b"smbfs" | b"smb3" | b"cifs") {
        return true;
    }
    // fstype ending in "-hosts" (e.g. "nfs-hosts"? actually ME_REMOTE
    // checks suffix "-hosts" on the *device* name per mountlist.c)
    if devname.ends_with(b"-hosts") {
        return true;
    }
    // Remote fstypes list (ME_REMOTE_0 in mountlist.c)
    matches!(
        fstype,
        b"afs"
            | b"coda"
            | b"dfs"
            | b"nfs"
            | b"nfs4"
            | b"smbfs"
            | b"cifs"
            | b"glusterfs"
            | b"kafs"
            | b"ncpfs"
            | b"smb3"
            | b"lustre"
            | b"gpfs"
            | b"autofs"
            | b"fuse.sshfs"
            | b"fuse.portal"
            | b"9p"
            | b"ceph"
            | b"moosefs"
            | b"orangefs"
            | b"pvfs2"
            | b"sshfs"
            | b"nfsd"
    )
}

struct MountFull {
    mountdir: Vec<u8>,
    remote: bool,
    dummy: bool,
}

/// mountlist.c ME_DUMMY_0 types + "none".
fn mount_type_is_dummy(fstype: &[u8]) -> bool {
    matches!(
        fstype,
        b"autofs"
            | b"proc"
            | b"subfs"
            | b"debugfs"
            | b"devpts"
            | b"fusectl"
            | b"fuse.portal"
            | b"mqueue"
            | b"rpc_pipefs"
            | b"sysfs"
            | b"devfs"
            | b"kernfs"
            | b"ignore"
            | b"none"
    )
}

/// unescape_tab(): \NNN octal escapes (3 digits, first 0-3).
fn unescape_octal(b: &mut Vec<u8>) {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 4 <= b.len()
            && (b'0'..=b'3').contains(&b[i + 1])
            && (b'0'..=b'7').contains(&b[i + 2])
            && (b'0'..=b'7').contains(&b[i + 3])
        {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    *b = out;
}

/// read_file_system_list(false) over /proc/self/mountinfo (cached).
fn mount_table_full() -> &'static [MountFull] {
    use std::sync::OnceLock;
    static T: OnceLock<Vec<MountFull>> = OnceLock::new();
    T.get_or_init(|| {
        let mut ents = Vec::new();
        let data = match std::fs::read("/proc/self/mountinfo") {
            Ok(d) => d,
            Err(_) => return ents,
        };
        for line in data.split(|&c| c == b'\n') {
            if line.is_empty() {
                continue;
            }
            let fields: Vec<&[u8]> = line.split(|&c| c == b' ').collect();
            if fields.len() < 7 {
                continue;
            }
            let dash = match fields.iter().position(|f| *f == b"-") {
                Some(d) => d,
                None => continue,
            };
            if dash + 2 >= fields.len() {
                continue;
            }
            let fstype = fields[dash + 1];
            let mut src = fields[dash + 2].to_vec();
            let mut target = fields[4].to_vec();
            unescape_octal(&mut target);
            unescape_octal(&mut src);
            ents.push(MountFull {
                remote: mount_is_remote(fstype, &src),
                dummy: mount_type_is_dummy(fstype),
                mountdir: target,
            });
        }
        ents
    })
}

// ==================================================================
// nstrftime/fprintftime — subset port covering du's needs
// ==================================================================

struct Tm {
    sec: i64,
    nsec: i64,
    tm: libc::tm,
}

fn local_tm(sec: i64) -> Option<libc::tm> {
    unsafe {
        let t = sec as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            None
        } else {
            Some(tm)
        }
    }
}

/// nl_langinfo for month/weekday names (LC_TIME).
fn locale_is_utf8() -> bool {
    // locale_charset() == "UTF-8" (case-insensitive per c_strcasecmp)
    let cs = langinfo(libc::CODESET);
    cs.eq_ignore_ascii_case(b"UTF-8")
}

fn langinfo(item: libc::c_int) -> Vec<u8> {
    unsafe {
        let p = libc::nl_langinfo(item);
        if p.is_null() {
            return Vec::new();
        }
        std::ffi::CStr::from_ptr(p).to_bytes().to_vec()
    }
}

type TmNames = (Vec<Vec<u8>>, Vec<Vec<u8>>, Vec<Vec<u8>>, Vec<Vec<u8>>);

fn tm_names() -> TmNames {
    // returns (abday, day, abmon, mon)
    let mut abday = Vec::new();
    let mut day = Vec::new();
    let mut abmon = Vec::new();
    let mut mon = Vec::new();
    for i in 0..7 {
        abday.push(langinfo(libc::ABDAY_1 + i));
        day.push(langinfo(libc::DAY_1 + i));
    }
    for i in 0..12 {
        abmon.push(langinfo(libc::ABMON_1 + i));
        mon.push(langinfo(libc::MON_1 + i));
    }
    (abday, day, abmon, mon)
}

fn apply_case(s: &mut [u8], low: bool, up: bool) {
    if low {
        for c in s.iter_mut() {
            *c = c.to_ascii_lowercase();
        }
    } else if up {
        for c in s.iter_mut() {
            *c = c.to_ascii_uppercase();
        }
    }
}

/// width_add/width_cpy: prepend `width - len` fill chars ('0'/'+' pad →
/// '0', anything else → ' '); pad '-' or width < 0 → no padding.
fn pad_width(s: Vec<u8>, pad: u8, width: i32) -> Vec<u8> {
    if pad == b'-' || width < 0 {
        return s;
    }
    let w = width as usize;
    if s.len() >= w {
        return s;
    }
    let fill = if pad == b'0' || pad == b'+' {
        b'0'
    } else {
        b' '
    };
    let mut out = Vec::with_capacity(w);
    out.resize(w - s.len(), fill);
    out.extend_from_slice(&s);
    out
}

/// DO_NUMBER / DO_SIGNED_NUMBER semantics: digits zero-padded to `digits`,
/// then width-padded with `pad` ('0' default for numbers).
fn num_str(v: i64, digits: usize, pad: u8, width: i32) -> Vec<u8> {
    let neg = v < 0;
    let mag = v.unsigned_abs();
    let mut s = mag.to_string().into_bytes();
    while s.len() < digits {
        s.insert(0, b'0');
    }
    if neg {
        s.insert(0, b'-');
    }
    pad_width(s, pad, width)
}

/// fprintftime: format `when` (sec+nsec) per `format` into out.
/// `tz` is the local timezone (already applied via localtime).
pub(crate) fn fprintftime(format: &[u8], when: &Tm, out: &mut Vec<u8>) {
    fprintftime_up(format, when, out, false)
}

fn fprintftime_up(format: &[u8], when: &Tm, out: &mut Vec<u8>, upcase: bool) {
    let tm = &when.tm;
    let (abday, day, abmon, mon) = tm_names();
    let year: i64 = tm.tm_year as i64 + 1900;
    let isoywd = iso_week_date(year, (tm.tm_yday + 1) as i64, tm.tm_wday as i64);
    // nstrftime keeps to_uppcase/to_lowcase function-scope: '^' sets
    // to_uppcase permanently; %P forces to_lowcase; per-directive '#'
    // mutates them for that directive's output.
    let mut to_uppcase = upcase;
    let mut to_lowcase = false;
    let mut i = 0;
    while i < format.len() {
        let c = format[i];
        if c != b'%' {
            out.push(c);
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        if i >= format.len() {
            // trailing '%' → literal
            out.push(b'%');
            break;
        }
        // flags — nstrftime: '_','-','+','0' are pad chars; '^' sets
        // to_uppcase; '#' is per-directive change_case.
        let mut pad: Option<u8> = None;
        let mut change_case = false;
        loop {
            if i >= format.len() {
                break;
            }
            match format[i] {
                b'_' => pad = Some(b' '),
                b'-' => pad = Some(b'-'),
                b'+' => pad = Some(b'+'),
                b'0' => pad = Some(b'0'),
                b'^' => to_uppcase = true,
                b'#' => change_case = true,
                _ => break,
            }
            i += 1;
        }
        // width
        let mut width: i32 = -1;
        while i < format.len() && format[i].is_ascii_digit() {
            width = if width < 0 { 0 } else { width };
            width = width
                .saturating_mul(10)
                .saturating_add((format[i] - b'0') as i32);
            i += 1;
        }
        // modifier E/O
        let mut modifier = 0u8;
        if i < format.len() && (format[i] == b'E' || format[i] == b'O') {
            modifier = format[i];
            i += 1;
        }
        if i >= format.len() {
            // '%' at end after modifiers → literal whole spec
            out.extend_from_slice(&format[start..i]);
            break;
        }
        let conv = format[i];
        i += 1;
        // pad defaults: '0' for numbers, space for text (nstrftime pad==0)
        let p_num = pad.unwrap_or(b'0');
        let p_txt = pad.unwrap_or(b' ');
        let w = if width < 0 { -1 } else { width };
        macro_rules! emit_num {
            ($v:expr, $d:expr) => {{
                let mut s = num_str($v, $d, p_num, w);
                apply_case(&mut s, to_lowcase, to_uppcase);
                out.extend_from_slice(&s);
            }};
        }
        macro_rules! emit_str {
            ($s:expr) => {{
                let mut s = $s;
                apply_case(&mut s, to_lowcase, to_uppcase);
                out.extend_from_slice(&pad_width(s, p_txt, w));
            }};
        }
        macro_rules! emit_lit {
            () => {{
                out.extend_from_slice(&format[start..i]);
            }};
        }
        // bad_format guard for E/O on directives that reject them
        // Precise modifier legality (nstrftime): E allowed only on
        // c,C,x,X,y,Y? and O only on numeric fields. Implement inline:
        let legal = match conv {
            b'c' | b'x' | b'X' | b'y' | b'Y' | b'C' => modifier == 0 || modifier == b'E',
            b'd' | b'e' | b'H' | b'I' | b'j' | b'm' | b'M' | b'S' | b'u' | b'U' | b'V' | b'w'
            | b'W' | b'g' | b'G' => modifier == 0 || modifier == b'O',
            b'Z' | b'z' | b'%' | b'a' | b'A' | b'b' | b'h' | b'B' | b'D' | b'F' | b'k' | b'l'
            | b'n' | b'P' | b'p' | b'q' | b'R' | b'r' | b's' | b'T' | b't' | b'N' | b':' => {
                modifier == 0
            }
            _ => true, // unknown → literal
        };
        if !legal {
            emit_lit!();
            continue;
        }
        match conv {
            b'%' => out.push(b'%'),
            b'a' | b'A' | b'b' | b'h' | b'B' => {
                if change_case {
                    to_uppcase = true;
                    to_lowcase = false;
                }
                let idx = if conv == b'a' || conv == b'A' {
                    tm.tm_wday as usize
                } else {
                    tm.tm_mon as usize
                };
                let s = match conv {
                    b'a' => abday[idx].clone(),
                    b'A' => day[idx].clone(),
                    b'b' | b'h' => abmon[idx].clone(),
                    _ => mon[idx].clone(),
                };
                emit_str!(s);
            }
            b'c' => {
                // %c = D_T_FMT recursive
                let f = langinfo(libc::D_T_FMT);
                if f.is_empty() {
                    emit_lit!();
                } else {
                    fprintftime_up(&f, when, out, to_uppcase);
                }
            }
            b'C' => {
                let tm_year = tm.tm_year as i64;
                let neg_year = tm_year < -1900;
                let zero_1899 = !neg_year && tm_year < 0;
                let century = (tm_year - 99 * i64::from(zero_1899)) / 100 + 19;
                let _ = neg_year;
                emit_num!(century, 2)
            }
            b'x' => {
                let f = langinfo(libc::D_FMT);
                if f.is_empty() {
                    emit_lit!();
                } else {
                    fprintftime_up(&f, when, out, to_uppcase);
                }
            }
            b'X' => {
                let f = langinfo(libc::T_FMT);
                if f.is_empty() {
                    emit_lit!();
                } else {
                    fprintftime_up(&f, when, out, to_uppcase);
                }
            }
            b'D' => {
                // %m/%d/%y subformat
                let sub = format!("{:02}/{:02}/{:02}", tm.tm_mon + 1, tm.tm_mday, year % 100);
                emit_str!(sub.into_bytes());
            }
            b'd' => emit_num!(tm.tm_mday as i64, 2),
            b'e' => {
                // space-padded day
                let s = format!("{:2}", tm.tm_mday);
                emit_str!(s.into_bytes());
            }
            b'F' => {
                let sub = format!("{:04}-{:02}-{:02}", year, tm.tm_mon + 1, tm.tm_mday);
                emit_str!(sub.into_bytes());
            }
            b'H' => emit_num!(tm.tm_hour as i64, 2),
            b'I' => {
                let h = tm.tm_hour % 12;
                emit_num!(if h == 0 { 12 } else { h } as i64, 2)
            }
            b'k' => {
                let s = format!("{:2}", tm.tm_hour);
                emit_str!(s.into_bytes());
            }
            b'l' => {
                let h = tm.tm_hour % 12;
                let h = if h == 0 { 12 } else { h };
                let s = format!("{:2}", h);
                emit_str!(s.into_bytes());
            }
            b'j' => emit_num!((tm.tm_yday + 1) as i64, 3),
            b'M' => emit_num!(tm.tm_min as i64, 2),
            b'm' => emit_num!((tm.tm_mon + 1) as i64, 2),
            b'N' => {
                // GNU extension: nanoseconds with width semantics
                let mut n = when.nsec;
                let ns_digits = 9i32;
                let width = if w < 0 { ns_digits } else { w };
                let mut ndigs = ns_digits;
                let mut nn = n;
                while width < ndigs || (1 < ndigs && nn % 10 == 0) {
                    ndigs -= 1;
                    nn /= 10;
                }
                n = nn;
                let mut s = vec![0u8; ndigs as usize];
                for j in (0..ndigs as usize).rev() {
                    s[j] = b'0' + (n % 10) as u8;
                    n /= 10;
                }
                // width_cpy(0, ndigs, buf) then width_add(width-ndigs):
                // digits first, then (width-ndigs) pad chars appended.
                // pad defaults to '0' for %N.
                let p = p_num;
                let extra = width - ndigs;
                if extra > 0 && p != b'-' {
                    let fill = if p == b'0' || p == b'+' { b'0' } else { b' ' };
                    s.resize(s.len() + extra as usize, fill);
                }
                out.extend_from_slice(&s);
            }
            b'n' => out.push(b'\n'),
            b'P' => {
                // %P forces to_lowcase permanently (nstrftime.c)
                to_lowcase = true;
                let s = if tm.tm_hour < 12 {
                    b"am".to_vec()
                } else {
                    b"pm".to_vec()
                };
                emit_str!(s);
            }
            b'p' => {
                if change_case {
                    to_uppcase = false;
                    to_lowcase = true;
                }
                let s = if tm.tm_hour < 12 {
                    langinfo(libc::AM_STR)
                } else {
                    langinfo(libc::PM_STR)
                };
                emit_str!(s);
            }
            b'q' => emit_num!((((tm.tm_mon as i64) * 11) >> 5) + 1, 1),
            b'R' => {
                let sub = format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
                emit_str!(sub.into_bytes());
            }
            b'r' => {
                let f = langinfo(libc::T_FMT_AMPM);
                if f.is_empty() {
                    let sub = format!(
                        "{:02}:{:02}:{:02} {}",
                        tm.tm_hour % 12 + if tm.tm_hour % 12 == 0 { 12 } else { 0 },
                        tm.tm_min,
                        tm.tm_sec,
                        if tm.tm_hour < 12 { "AM" } else { "PM" }
                    );
                    emit_str!(sub.into_bytes());
                } else {
                    fprintftime_up(&f, when, out, to_uppcase);
                }
            }
            b'S' => emit_num!(tm.tm_sec as i64, 2),
            b's' => emit_num!(when.sec, 1),
            b'T' => {
                let sub = format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec);
                emit_str!(sub.into_bytes());
            }
            b't' => out.push(b'\t'),
            b'u' => emit_num!(((tm.tm_wday + 6) % 7 + 1) as i64, 1),
            b'U' => emit_num!(week_num(tm, false) as i64, 2),
            b'V' => emit_num!(isoywd.0, 2),
            b'g' => emit_num!(isoywd.1 % 100, 2),
            b'G' => emit_num!(isoywd.1, 4),
            b'W' => emit_num!(week_num(tm, true) as i64, 2),
            b'w' => emit_num!(tm.tm_wday as i64, 1),
            b'Y' => emit_num!(year, 4),
            b'y' => emit_num!(year % 100, 2),
            b'Z' => {
                if change_case {
                    to_uppcase = false;
                    to_lowcase = true;
                }
                let z = unsafe {
                    let p = tzname[if tm.tm_isdst > 0 { 1 } else { 0 }];
                    if p.is_null() {
                        Vec::new()
                    } else {
                        std::ffi::CStr::from_ptr(p).to_bytes().to_vec()
                    }
                };
                emit_str!(z);
            }
            b':' => {
                // conv was ':'; count extra colons then require 'z'.
                let mut extra = 0usize;
                while i + extra < format.len() && format[i + extra] == b':' {
                    extra += 1;
                }
                let total = 1 + extra; // incl. the ':' conv itself
                i += extra;
                if i >= format.len() || format[i] != b'z' {
                    // bad_format: emit literal from '%' through here
                    out.extend_from_slice(&format[start..=i.min(format.len() - 1)]);
                    continue;
                }
                i += 1; // consume 'z'
                if tm.tm_isdst < 0 {
                    continue;
                }
                let diff = tm.tm_gmtoff;
                let neg = diff < 0 || (diff == 0 && zone_starts_neg());
                let a = diff.abs();
                let (hh, mm, ss) = (a / 3600, (a % 3600) / 60, a % 60);
                let sign = if neg { b'-' } else { b'+' };
                match total {
                    1 => out.extend_from_slice(
                        &format!("{}{:02}:{:02}", sign as char, hh, mm).into_bytes(),
                    ),
                    2 => out.extend_from_slice(
                        &format!("{}{:02}:{:02}:{:02}", sign as char, hh, mm, ss).into_bytes(),
                    ),
                    _ => {
                        if ss != 0 {
                            out.extend_from_slice(
                                &format!("{}{:02}:{:02}:{:02}", sign as char, hh, mm, ss)
                                    .into_bytes(),
                            );
                        } else if mm != 0 {
                            out.extend_from_slice(
                                &format!("{}{:02}:{:02}", sign as char, hh, mm).into_bytes(),
                            );
                        } else {
                            out.extend_from_slice(
                                &format!("{}{:02}", sign as char, hh).into_bytes(),
                            );
                        }
                    }
                }
            }
            b'z' => {
                if tm.tm_isdst < 0 {
                    continue;
                }
                let diff = tm.tm_gmtoff;
                let neg = diff < 0 || (diff == 0 && zone_starts_neg());
                let a = diff.abs();
                let (hh, mm) = (a / 3600, (a % 3600) / 60);
                let sign = if neg { b'-' } else { b'+' };
                // width default for %z is 5 with '0' pad
                let s = vec![
                    sign,
                    b'0' + (hh / 10) as u8,
                    b'0' + (hh % 10) as u8,
                    b'0' + (mm / 10) as u8,
                    b'0' + (mm % 10) as u8,
                ];
                // %z goes through width_add (pad==0 → space pad)
                out.extend_from_slice(&pad_width(s, p_txt, w));
            }
            _ => {
                // unknown → literal directive
                out.extend_from_slice(&format[start..i]);
            }
        }
    }
}

extern "C" {
    static tzname: [*mut libc::c_char; 2];
    static mut stdin: *mut libc::FILE;
}

fn zone_starts_neg() -> bool {
    unsafe {
        let z = tzname[0];
        if z.is_null() {
            return false;
        }
        *z == b'-' as i8
    }
}

fn iso_week_date(year: i64, yday: i64, wday: i64) -> (i64, i64) {
    // ISO 8601 week: week 1 contains first Thursday.
    // wday: 0=Sun..6=Sat → iso weekday 1=Mon..7=Sun
    let iso_wday = ((wday + 6) % 7) + 1;
    // Thursday of current week:
    let thursday_yday = yday - iso_wday + 4;
    let _thursday_year = if thursday_yday < 1 {
        year - 1
    } else if thursday_yday > days_in_year(year) {
        year + 1
    } else {
        year
    };
    // week number = (yday_of_thursday_in_its_year - 1)/7 + 1
    let ty = thursday_yday;
    let ty_year = if ty < 1 { days_in_year(year - 1) } else { ty };
    let _ = ty_year;
    // simpler: week = (ordinal day of thursday)/7 + 1 where ordinal
    // counts from year's first Thursday... use standard formula:
    let week = (yday - iso_wday + 10) / 7;
    let (mut wy, mut ww) = (year, week);
    if week < 1 {
        wy = year - 1;
        ww = iso_weeks_in_year(wy);
    } else if week > iso_weeks_in_year(year) {
        wy = year + 1;
        ww = 1;
    }
    (ww, wy)
}

fn days_in_year(y: i64) -> i64 {
    if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
        366
    } else {
        365
    }
}

fn iso_weeks_in_year(y: i64) -> i64 {
    // 53 if Jan 1 is Thursday, or leap year and Jan 1 is Wednesday
    let jan1 = (y + (y - 1) / 4 - (y - 1) / 100 + (y - 1) / 400) % 7; // 0=Sun
    let jan1 = ((jan1 % 7) + 7) % 7;
    if jan1 == 4 || (jan1 == 3 && days_in_year(y) == 366) {
        53
    } else {
        52
    }
}

/// %U/%W week numbers: week 1 starts with first Sunday (U) /
/// first Monday (W); earlier days are week 0.
fn week_num(tm: &libc::tm, monday_start: bool) -> i32 {
    let yday = tm.tm_yday as i64;
    let jan1 = (tm.tm_wday as i64 - yday).rem_euclid(7); // 0=Sun
    let offset = if monday_start {
        // first Monday: jan1→Mon offset
        let jan1_mon = (jan1 + 6) % 7; // 0=Mon
        (7 - jan1_mon) % 7
    } else {
        (7 - jan1) % 7 // first Sunday (jan1 0=Sun)
    };
    if yday < offset {
        0
    } else {
        ((yday - offset) / 7 + 1) as i32
    }
}

// ==================================================================
// fts walker — gnulib fts.c subset for du (single-root traversals,
// NOSTAT/NSOK/AGAIN, PHYSICAL/LOGICAL/COMFOLLOW, XDEV, cycle check)
// ==================================================================

pub const FTS_ROOTLEVEL: usize = 0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FtsInfo {
    D,       // preorder directory
    DP,      // postorder directory
    DNR,     // directory not readable
    ERR,     // error
    DC,      // directory cycle
    F,       // regular file
    SL,      // symbolic link
    SLNONE,  // dangling symlink (stat follow failed)
    NS,      // stat failed
    NSOK,    // stat pending (du will fts_set(AGAIN))
    DEFAULT, // other (fifo, socket, device...)
    DOT,
}

pub struct FtsEnt {
    pub info: FtsInfo,
    pub errno: i32,
    pub level: usize,
    pub path: Vec<u8>,
    pub name: Vec<u8>,
    pub stat: libc::stat,
    pub stat_valid: bool,
    pub stat_required: bool,
    pub parent: i64,
    pub cycle: i64,
    /// fts_instr pending: 1=AGAIN, 2=SKIP
    pub instr: u8,
    /// child ent indices (filled by read_children, drained to frame)
    pub children_buf: Vec<usize>,
}

struct DirFrame {
    ent: usize,
    children: Vec<usize>,
    idx: usize,
}

pub struct Fts {
    ents: Vec<FtsEnt>,
    frames: Vec<DirFrame>,
    logical: bool,
    comfollow: bool,
    xdev: bool,
    tight_cycle: bool,
    nostat: bool,
    fts_dev: u64,
    dev_set: bool,
    cycle_map: std::collections::HashMap<(u64, u64), usize>,
    root: usize,
    root_emitted: bool,
    root_done: bool,
    /// ent index whose post-event action is pending (delivered but
    /// fts_read hasn't advanced past it)
    last: Option<usize>,
    /// ent queued for DP emission after SKIP/XDEV (info already DP)
    skip_dp: Option<usize>,
    /// ent queued for AGAIN re-stat
    again_ent: Option<usize>,
}

unsafe impl Send for Fts {}

fn stat_at(dirfd: i32, path: &[u8], follow: bool) -> Result<libc::stat, i32> {
    let c = std::ffi::CString::new(path).map_err(|_| libc::EINVAL)?;
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
        if libc::fstatat(dirfd, c.as_ptr(), &mut st, flags) != 0 {
            return Err(*libc::__errno_location());
        }
        Ok(st)
    }
}

fn stat_path(path: &[u8], follow: bool) -> Result<libc::stat, i32> {
    stat_at(libc::AT_FDCWD, path, follow)
}

fn mode_is_dir(m: u32) -> bool {
    (m & libc::S_IFMT) == libc::S_IFDIR
}
fn mode_is_lnk(m: u32) -> bool {
    (m & libc::S_IFMT) == libc::S_IFLNK
}
fn mode_is_reg(m: u32) -> bool {
    (m & libc::S_IFMT) == libc::S_IFREG
}

fn classify_stat(s: &libc::stat) -> FtsInfo {
    let m = s.st_mode;
    if mode_is_dir(m) {
        FtsInfo::D
    } else if mode_is_lnk(m) {
        FtsInfo::SL
    } else if mode_is_reg(m) {
        FtsInfo::F
    } else {
        FtsInfo::DEFAULT
    }
}

fn basename(p: &[u8]) -> Vec<u8> {
    match p.iter().rposition(|&c| c == b'/') {
        Some(i) => p[i + 1..].to_vec(),
        None => p.to_vec(),
    }
}

fn join_path(parent: &[u8], name: &[u8]) -> Vec<u8> {
    let mut v = parent.to_vec();
    if !v.ends_with(b"/") {
        v.push(b'/');
    }
    v.extend_from_slice(name);
    v
}

impl Fts {
    /// fts_open(char **{operand}) — du always opens one file at a time.
    pub fn open(
        operand: &[u8],
        logical: bool,
        comfollow: bool,
        xdev: bool,
        tight_cycle: bool,
    ) -> Self {
        // FTS_VERBATIM unset: collapse trailing '/' runs (keep '//' root
        // and single '/').
        let mut name = operand.to_vec();
        if name.len() > 2 && name.last() == Some(&b'/') {
            while name.len() > 1 && name[name.len() - 2] == b'/' {
                name.pop();
            }
        }
        let mut fts = Fts {
            ents: Vec::new(),
            frames: Vec::new(),
            logical,
            comfollow,
            xdev,
            tight_cycle,
            nostat: true,
            fts_dev: 0,
            dev_set: false,
            cycle_map: std::collections::HashMap::new(),
            root: 0,
            root_emitted: false,
            root_done: false,
            last: None,
            skip_dp: None,
            again_ent: None,
        };
        // fts_stat for root: follow = LOGICAL || (COMFOLLOW && ROOTLEVEL)
        let follow = logical || comfollow;
        let (info, st, errno) = match stat_path(&name, follow) {
            Ok(s) => (classify_stat(&s), s, 0),
            Err(e) => {
                if follow && e == libc::ENOENT {
                    if let Ok(s) = stat_path(&name, false) {
                        (FtsInfo::SLNONE, s, 0)
                    } else {
                        (FtsInfo::NS, unsafe { std::mem::zeroed() }, e)
                    }
                } else {
                    (FtsInfo::NS, unsafe { std::mem::zeroed() }, e)
                }
            }
        };
        fts.ents.push(FtsEnt {
            info,
            errno,
            level: FTS_ROOTLEVEL,
            path: name.clone(),
            name: basename(&name),
            stat: st,
            stat_valid: info != FtsInfo::NS,
            stat_required: true,
            parent: -1,
            cycle: -1,
            instr: 0,
            children_buf: Vec::new(),
        });
        fts.root = 0;
        fts
    }

    pub fn ent(&self, i: usize) -> &FtsEnt {
        &self.ents[i]
    }
    pub fn ent_mut(&mut self, i: usize) -> &mut FtsEnt {
        &mut self.ents[i]
    }
    pub fn len(&self) -> usize {
        self.ents.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ents.is_empty()
    }

    /// fts_read → ent index or None (EOF).
    pub fn read(&mut self) -> Option<usize> {
        loop {
            // FTS_AGAIN pending: re-stat and return same ent.
            if let Some(e) = self.again_ent.take() {
                self.restat(e);
                self.last = Some(e);
                return Some(e);
            }
            // SKIP/XDEV-converted DP (or DNR/ERR) pending emission.
            if let Some(e) = self.skip_dp.take() {
                self.last = Some(e);
                return Some(e);
            }
            // Advance past `last` ent's post-event action.
            if let Some(e) = self.last.take() {
                if !self.advance_past(e) {
                    continue;
                }
            }
            // Emit next event.
            if let Some(e) = self.next_event() {
                self.last = Some(e);
                return Some(e);
            }
            return None;
        }
    }

    /// Post-event processing for ent `e` (already delivered).
    /// Returns false if it queued another immediate event (skip_dp).
    fn advance_past(&mut self, e: usize) -> bool {
        let info = self.ents[e].info;
        if info == FtsInfo::D {
            // instr SKIP or XDEV-crossing → convert to DP, emit now.
            if self.ents[e].instr == 2
                || (self.xdev && self.dev_set && self.ents[e].stat.st_dev != self.fts_dev)
            {
                self.ents[e].instr = 0;
                self.ents[e].info = FtsInfo::DP;
                self.leave_dir(e);
                self.skip_dp = Some(e);
                return false;
            }
            // descend: read children (may fail → DNR/ERR on same ent)
            match self.read_children(e) {
                Ok(()) => {
                    // push frame
                    let kids = self.ents_children_drain(e);
                    self.frames.push(DirFrame {
                        ent: e,
                        children: kids,
                        idx: 0,
                    });
                }
                Err((info2, errno)) => {
                    self.ents[e].info = info2;
                    self.ents[e].errno = errno;
                    self.ents[e].stat_valid = true; // stat from preorder
                                                    // emit same ent again with DNR/ERR — queue it
                    self.skip_dp = Some(e);
                    return false;
                }
            }
            return true;
        }
        // DP/leaf/DC/DNR/ERR/NSOK-consumed: nothing to do
        true
    }

    /// children drained into a Vec (we keep them in the frame).
    fn ents_children_drain(&mut self, e: usize) -> Vec<usize> {
        std::mem::take(&mut self.ents[e].children_buf)
    }

    /// Read directory `e`; on success fill ents[e].children_buf and
    /// return Ok. On opendir failure → Err((DNR, errno)); readdir
    /// failure → Err((ERR, errno)).
    fn read_children(&mut self, e: usize) -> Result<(), (FtsInfo, i32)> {
        let path = self.ents[e].path.clone();
        let c = match std::ffi::CString::new(path.clone()) {
            Ok(c) => c,
            Err(_) => return Err((FtsInfo::DNR, libc::EINVAL)),
        };
        let dp = unsafe {
            let dp = libc::opendir(c.as_ptr());
            if dp.is_null() {
                let err = *libc::__errno_location();
                return Err((FtsInfo::DNR, err));
            }
            dp
        };
        // fts_build BREAD: with FTS_TIGHT_CYCLE_CHECK, re-stat the open
        // directory (reveals submount changes): LEAVE_DIR(old key) →
        // fstat(dirfd) → enter_dir(new key, may set FTS_DC).
        if self.tight_cycle {
            self.leave_dir(e);
            let fd = unsafe { libc::dirfd(dp) };
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(fd, &mut st) } == 0 {
                self.ents[e].stat = st;
            }
            self.enter_dir(e);
        }
        let parent_level = self.ents[e].level;
        let mut kids: Vec<(Vec<u8>, u8, i64)> = Vec::new();
        let mut read_err = 0i32;
        unsafe {
            // readdir sets errno only on error; clear stale errno first.
            *libc::__errno_location() = 0;
            loop {
                let de = libc::readdir(dp);
                if de.is_null() {
                    let err = *libc::__errno_location();
                    if err != 0 {
                        read_err = err;
                    }
                    break;
                }
                let d = &*de;
                let mut v = Vec::new();
                let mut j = 0;
                while *d.d_name.as_ptr().add(j) != 0 {
                    v.push(*d.d_name.as_ptr().add(j) as u8);
                    j += 1;
                }
                if v == b"." || v == b".." {
                    continue;
                }
                kids.push((v, d.d_type as u8, d.d_ino as i64));
            }
        }
        unsafe { libc::closedir(dp) };
        if read_err != 0 {
            return Err((FtsInfo::ERR, read_err));
        }
        if kids.len() >= 10000 {
            // dirent_inode_sort_may_be_useful: fts.c filesystem_type()
            // returns 0 unless FTS_CWDFD — which fts_open CLEARS for
            // FTS_LOGICAL — so under -L the fs-type check is skipped
            // entirely and the sort always applies. Otherwise fstatfs
            // the dir: skip sort for S_MAGIC_LUSTRE/CIFS/NFS/TMPFS.
            let useful = if self.logical {
                true
            } else {
                let mut st: libc::statfs = unsafe { std::mem::zeroed() };
                let c2 = std::ffi::CString::new(path.clone()).unwrap();
                unsafe {
                    if libc::statfs(c2.as_ptr(), &mut st) != 0 {
                        true
                    } else {
                        !matches!(
                            st.f_type,
                            0x0BD00BD0 // S_MAGIC_LUSTRE
                                | 0xFF534D42 // S_MAGIC_CIFS
                                | 0x6969 // S_MAGIC_NFS
                                | 0x1021994 // S_MAGIC_TMPFS
                        )
                    }
                }
            };
            if useful {
                kids.sort_by_key(|k| k.2);
            }
        }
        for (name, dtype, _ino) in kids {
            let cpath = join_path(&self.ents[e].path, &name);
            let level = parent_level + 1;
            // fts_build NSOK classification
            let dt_known = dtype != libc::DT_UNKNOWN;
            let dt_dir = dtype == libc::DT_DIR;
            let dt_lnk = dtype == libc::DT_LNK;
            let physical = !self.logical; // FTS_PHYSICAL bit semantics
            let skip_stat = self.nostat && dt_known && !dt_dir && (physical || !dt_lnk);
            self.ents.push(FtsEnt {
                info: FtsInfo::NSOK,
                errno: 0,
                level,
                path: cpath,
                name,
                stat: unsafe { std::mem::zeroed() },
                stat_valid: false,
                stat_required: !skip_stat,
                parent: e as i64,
                cycle: -1,
                instr: 0,
                children_buf: Vec::new(),
            });
            let ni = self.ents.len() - 1;
            self.ents[e].children_buf.push(ni);
        }
        Ok(())
    }

    /// Next event to deliver: first un-emitted child of top frame,
    /// else DP of exhausted frame, else root, else None.
    fn next_event(&mut self) -> Option<usize> {
        // root not yet emitted
        if !self.root_emitted {
            self.root_emitted = true;
            let r = self.root;
            // fts_dev for XDEV: set when root-level FTS_D delivered
            if self.ents[r].info == FtsInfo::D {
                if !self.dev_set {
                    self.fts_dev = self.ents[r].stat.st_dev;
                    self.dev_set = true;
                }
                // enter_dir cycle check happens before delivery
                self.enter_dir(r);
            }
            return Some(r);
        }
        // children of top frame
        if let Some(_top) = self.frames.last() {
            let (ent, _idx) = {
                let f = self.frames.last().unwrap();
                (f.ent, f.idx)
            };
            let _ = ent;
            let child_opt = {
                let f = self.frames.last_mut().unwrap();
                if f.idx < f.children.len() {
                    let c = f.children[f.idx];
                    f.idx += 1;
                    Some(c)
                } else {
                    None
                }
            };
            if let Some(c) = child_opt {
                self.resolve_child(c);
                // XDEV-D→DP conversion happens in advance_past,
                // but cycle check for FTS_D happens BEFORE delivery
                // (check_for_dir → enter_dir). Apply now:
                if self.ents[c].info == FtsInfo::D {
                    self.enter_dir(c);
                }
                return Some(c);
            }
            // frame exhausted → emit DP (or preserved DC) for it
            let f = self.frames.pop().unwrap();
            let d = f.ent;
            if self.ents[d].info == FtsInfo::DC {
                // cycle detected post-open: keep DC, no LEAVE_DIR
            } else {
                self.leave_dir(d);
                if self.ents[d].info == FtsInfo::D {
                    self.ents[d].info = FtsInfo::DP;
                }
            }
            if d == self.root {
                self.root_done = true;
            }
            // DP delivered; its post-event = nothing (leaf-like)
            return Some(d);
        }
        if self.root_done {
            return None;
        }
        // root was a leaf (non-D): nothing more after its event
        if self.frames.is_empty() && self.ents[self.root].info != FtsInfo::D {
            self.root_done = true;
            return None;
        }
        // root D with no frame and not done: advance_past should
        // have pushed a frame; if it didn't (e.g. root became
        // DNR/ERR/DC), treat as done after its event was consumed.
        if self.frames.is_empty() && self.last.is_none() {
            self.root_done = true;
            return None;
        }
        None
    }

    /// Resolve NSOK child: stat if required.
    fn resolve_child(&mut self, c: usize) {
        if self.ents[c].info != FtsInfo::NSOK {
            return;
        }
        if !self.ents[c].stat_required {
            return; // stays NSOK; du will fts_set(AGAIN)
        }
        self.restat(c);
    }

    /// fts_stat(p, follow): LOGICAL or COMFOLLOW-at-root → stat().
    fn restat(&mut self, e: usize) {
        let (path, level) = {
            let en = &self.ents[e];
            (en.path.clone(), en.level)
        };
        let follow = self.logical || (self.comfollow && level == FTS_ROOTLEVEL);
        match stat_path(&path, follow) {
            Ok(s) => {
                let en = &mut self.ents[e];
                en.stat = s;
                en.stat_valid = true;
                en.info = classify_stat(&s);
            }
            Err(err) => {
                if follow && err == libc::ENOENT {
                    if let Ok(s) = stat_path(&path, false) {
                        let en = &mut self.ents[e];
                        en.stat = s;
                        en.stat_valid = true;
                        en.info = FtsInfo::SLNONE;
                        return;
                    }
                }
                let en = &mut self.ents[e];
                en.info = FtsInfo::NS;
                en.errno = err;
                en.stat = unsafe { std::mem::zeroed() };
            }
        }
    }

    /// enter_dir: cycle detection before FTS_D delivery.
    fn enter_dir(&mut self, e: usize) {
        if !(self.tight_cycle || self.logical) {
            // loose cycle_check: compare against ancestor chain only
            // (no hash needed — walk parents)
            let st = self.ents[e].stat;
            let key = (st.st_dev, st.st_ino);
            let mut p = self.ents[e].parent;
            while p >= 0 {
                let pe = &self.ents[p as usize];
                if pe.stat.st_dev == key.0 && pe.stat.st_ino == key.1 {
                    self.ents[e].info = FtsInfo::DC;
                    self.ents[e].cycle = e as i64; // non-tight: self
                    return;
                }
                p = pe.parent;
            }
            return;
        }
        let st = self.ents[e].stat;
        let key = (st.st_dev, st.st_ino);
        if let Some(&prev) = self.cycle_map.get(&key) {
            self.ents[e].info = FtsInfo::DC;
            self.ents[e].cycle = prev as i64;
        } else {
            self.cycle_map.insert(key, e);
        }
    }

    /// leave_dir: remove from cycle map at DP time.
    fn leave_dir(&mut self, e: usize) {
        if self.tight_cycle || self.logical {
            let st = self.ents[e].stat;
            self.cycle_map.remove(&(st.st_dev, st.st_ino));
        }
    }

    /// fts_dev accessor (device of root-level dir, for XDEV).
    pub fn dev(&self) -> u64 {
        self.fts_dev
    }

    /// fts_set(FTS_AGAIN)
    pub fn set_again(&mut self, e: usize) {
        self.again_ent = Some(e);
        self.ents[e].instr = 1;
    }

    /// fts_set(FTS_SKIP) on a preorder dir ent.
    pub fn set_skip(&mut self, e: usize) {
        self.ents[e].instr = 2;
    }
}

// ==================================================================
// src/du.c — disk usage engine
// ==================================================================

#[derive(Clone, Copy, Default)]
struct DuInfo {
    size: u64, // blocks (or inodes/apparent bytes)
    inodes: u64,
    tmax_sec: i64,
    tmax_nsec: i64,
}

impl DuInfo {
    fn set(&mut self, size: u64, ts_sec: i64, ts_nsec: i64) {
        self.size = size;
        self.inodes = 1;
        self.tmax_sec = ts_sec;
        self.tmax_nsec = ts_nsec;
    }
    fn add(&mut self, o: &DuInfo) {
        self.size = self.size.saturating_add(o.size);
        self.inodes = self.inodes.saturating_add(o.inodes);
        if o.tmax_sec > self.tmax_sec
            || (o.tmax_sec == self.tmax_sec && o.tmax_nsec > self.tmax_nsec)
        {
            self.tmax_sec = o.tmax_sec;
            self.tmax_nsec = o.tmax_nsec;
        }
    }
}

#[derive(Clone)]
struct Dulvl {
    ent: DuInfo,
    subdir: DuInfo,
}

/// di_set: dev/ino hash set for hardlink dedup and mount points.
struct DiSet {
    map: std::collections::HashMap<(u64, u64), ()>,
}
impl DiSet {
    fn new() -> Self {
        DiSet {
            map: std::collections::HashMap::new(),
        }
    }
    /// returns true if newly inserted
    fn insert(&mut self, dev: u64, ino: u64) -> bool {
        self.map.insert((dev, ino), ()).is_none()
    }
}

/// system.h usable_st_size: st_size meaningful for reg/lnk (SHM/TMO
/// are 0 on Linux).
fn usable_st_size(sb: &libc::stat) -> bool {
    let m = sb.st_mode;
    (m & libc::S_IFMT) == libc::S_IFREG || (m & libc::S_IFMT) == libc::S_IFLNK
}

/// ST_NBLOCKS * ST_NBLOCKSIZE → bytes (st_blocks is 512-byte units,
/// S_BLKSIZE=512 on Linux).
fn st_blocks_512(sb: &libc::stat) -> u64 {
    (sb.st_blocks.max(0) as u64) * 512
}

/// get_stat_{mtime,atime,ctime} → (sec, nsec); time_type 0/1/2.
fn ts_of(sb: &libc::stat, time_type: i32) -> (i64, i64) {
    match time_type {
        1 => (sb.st_atime, sb.st_atime_nsec),
        2 => (sb.st_ctime, sb.st_ctime_nsec),
        _ => (sb.st_mtime, sb.st_mtime_nsec),
    }
}

struct Du {
    prog: Vec<u8>,
    // options
    opt_all: bool,
    apparent_size: bool,
    opt_count_all: bool,
    hash_all: bool,
    opt_nul: bool,
    print_grand_total: bool,
    opt_separate_dirs: bool,
    max_depth: i64,
    opt_threshold: i64,
    human_opts: i32,
    output_block_size: u64,
    opt_inodes: bool,
    opt_time: bool,
    time_type: i32,
    time_format: Vec<u8>,
    bit_xdev: bool,
    deref_logical: bool,
    deref_comfollow: bool,
    // state
    exclude: Exclude,
    di_files: DiSet,
    di_mnt: Option<DiSet>,
    dulvl: Vec<Dulvl>,
    prev_level: usize,
    tot_dui: DuInfo,
    ok: bool,
}

impl Du {
    fn print_size(&mut self, pdui: &DuInfo, string: &[u8]) {
        let n = if self.opt_inodes {
            pdui.inodes
        } else {
            pdui.size
        };
        if n == u64::MAX {
            out_write_all(b"Infinity");
        } else {
            let s = human_readable(n, self.human_opts, 1, self.output_block_size);
            out_write_all(&s);
        }
        if self.opt_time {
            out_write_all(b"\t");
            let tm = local_tm(pdui.tmax_sec).unwrap_or_else(|| unsafe { std::mem::zeroed() });
            let when = Tm {
                sec: pdui.tmax_sec,
                nsec: pdui.tmax_nsec,
                tm,
            };
            let mut buf = Vec::new();
            fprintftime(&self.time_format, &when, &mut buf);
            out_write_all(&buf);
        }
        out_write_all(b"\t");
        out_write_all(string);
        out_write_all(if self.opt_nul { b"\0" } else { b"\n" });
        flush_stdout();
    }

    fn error(&self, errno: i32, msg: &[u8]) {
        // error(0, errno, "%s", quoted) style callers pass full msg.
        let mut m = self.prog.clone();
        m.push(b':');
        m.push(b' ');
        m.extend_from_slice(msg);
        if errno != 0 {
            m.extend_from_slice(b": ");
            m.extend_from_slice(&errno_str(errno));
        }
        m.push(b'\n');
        stderr_write(&m);
    }

    /// mount_point_in_fts_cycle(ent): lazily build di_mnt then walk
    /// parents up to (excluding) the cycle ancestor.
    fn mount_point_in_cycle(&mut self, fts: &Fts, ent_idx: usize) -> bool {
        if self.di_mnt.is_none() {
            let mut s = DiSet::new();
            for m in mount_table_full() {
                if !m.remote && !m.dummy {
                    if let Ok(st) = stat_path(&m.mountdir, false) {
                        s.insert(st.st_dev, st.st_ino);
                    }
                }
            }
            self.di_mnt = Some(s);
        }
        let di_mnt = self.di_mnt.as_ref().unwrap();
        let cycle_idx = fts.ent(ent_idx).cycle;
        let mut cur = ent_idx as i64;
        while cur >= 0 && cur != cycle_idx {
            let e = fts.ent(cur as usize);
            if di_mnt.map.contains_key(&(e.stat.st_dev, e.stat.st_ino)) {
                return true;
            }
            cur = e.parent;
        }
        false
    }

    fn cycle_warning_required(&self, fts: &Fts, ent_idx: usize) -> bool {
        // (PHYSICAL && !COMFOLLOW) || (PHYSICAL && COMFOLLOW &&
        //  level != ROOTLEVEL); LOGICAL → false.
        if self.deref_logical {
            return false;
        }
        if !self.deref_comfollow {
            return true;
        }
        fts.ent(ent_idx).level != FTS_ROOTLEVEL
    }

    fn process_file(&mut self, fts: &mut Fts, ent_idx: usize) -> bool {
        let mut ok = true;
        let is_dir_type = {
            let i = fts.ent(ent_idx).info;
            i == FtsInfo::DP || i == FtsInfo::DNR
        };
        let file = fts.ent(ent_idx).path.clone();
        let mut info = fts.ent(ent_idx).info;
        let level = fts.ent(ent_idx).level;

        if info == FtsInfo::DNR {
            let mut m = b"cannot read directory ".to_vec();
            m.extend_from_slice(&quoteaf(&file));
            self.error(fts.ent(ent_idx).errno, &m);
            ok = false;
        } else if info != FtsInfo::DP {
            let mut excluded = excluded_file_name(&self.exclude, &file);
            if !excluded {
                if info == FtsInfo::NSOK {
                    fts.set_again(ent_idx);
                    if let Some(e2) = fts.read() {
                        debug_assert_eq!(e2, ent_idx);
                    }
                    info = fts.ent(ent_idx).info;
                }
                if info == FtsInfo::NS || info == FtsInfo::SLNONE {
                    let mut m = b"cannot access ".to_vec();
                    m.extend_from_slice(&quoteaf(&file));
                    self.error(fts.ent(ent_idx).errno, &m);
                    return false;
                }
                // XDEV: skip non-rootlevel entries on other devices
                if self.bit_xdev
                    && level > FTS_ROOTLEVEL
                    && fts.dev() != fts.ent(ent_idx).stat.st_dev
                {
                    excluded = true;
                }
            }
            let sb = fts.ent(ent_idx).stat;
            let hardlink_dup = !self.opt_count_all
                && (self.hash_all || (!mode_is_dir(sb.st_mode) && sb.st_nlink > 1))
                && !self.di_files.insert(sb.st_dev, sb.st_ino);
            if excluded || hardlink_dup {
                if info == FtsInfo::D {
                    fts.set_skip(ent_idx);
                    if let Some(e2) = fts.read() {
                        debug_assert_eq!(e2, ent_idx);
                    }
                }
                return true;
            }
            match info {
                FtsInfo::D => return true,
                FtsInfo::ERR => {
                    let m = quotef(&file);
                    self.error(fts.ent(ent_idx).errno, &m);
                    ok = false;
                }
                FtsInfo::DC => {
                    if self.cycle_warning_required(fts, ent_idx)
                        && !self.mount_point_in_cycle(fts, ent_idx)
                    {
                        // emit_cycle_warning
                        let mut m = b"WARNING: Circular directory structure.\n\
This almost certainly means that you have a corrupted file system.\n\
NOTIFY YOUR SYSTEM MANAGER.\n\
The following directory is part of the cycle:\n  "
                            .to_vec();
                        m.extend_from_slice(&quotef(&file));
                        m.push(b'\n');
                        let mut full = self.prog.clone();
                        full.push(b':');
                        full.push(b' ');
                        full.extend_from_slice(&m);
                        stderr_write(&full);
                        return false;
                    }
                    return true;
                }
                _ => {}
            }
        }

        // Accumulate duinfo.
        let sb = fts.ent(ent_idx).stat;
        let size = if self.apparent_size {
            if usable_st_size(&sb) {
                sb.st_size.max(0) as u64
            } else {
                0
            }
        } else {
            st_blocks_512(&sb)
        };
        let (ts_sec, ts_nsec) = ts_of(&sb, self.time_type);
        let mut dui = DuInfo::default();
        dui.set(size, ts_sec, ts_nsec);
        let mut dui_to_print = dui;

        let lvl = level;
        if self.dulvl.len() <= lvl {
            let newlen = if self.dulvl.is_empty() {
                lvl + 10
            } else {
                lvl * 2
            };
            self.dulvl.resize(
                newlen,
                Dulvl {
                    ent: DuInfo::default(),
                    subdir: DuInfo::default(),
                },
            );
        }
        if lvl == self.prev_level {
            // common case
        } else if lvl > self.prev_level {
            for i in self.prev_level + 1..=lvl {
                self.dulvl[i].ent = DuInfo::default();
                self.dulvl[i].subdir = DuInfo::default();
            }
        } else {
            debug_assert_eq!(lvl + 1, self.prev_level);
            dui_to_print.add(&self.dulvl[self.prev_level].ent);
            if !self.opt_separate_dirs {
                dui_to_print.add(&self.dulvl[self.prev_level].subdir);
            }
            let (pe, ps) = (
                self.dulvl[self.prev_level].ent,
                self.dulvl[self.prev_level].subdir,
            );
            self.dulvl[lvl].subdir.add(&pe);
            self.dulvl[lvl].subdir.add(&ps);
        }
        self.prev_level = lvl;

        if !(self.opt_separate_dirs && is_dir_type) {
            self.dulvl[lvl].ent.add(&dui);
        }
        self.tot_dui.add(&dui);

        if (is_dir_type && lvl as u64 <= self.max_depth as u64)
            || (self.opt_all && lvl as u64 <= self.max_depth as u64)
            || lvl == 0
        {
            let v = if self.opt_inodes {
                dui_to_print.inodes
            } else {
                dui_to_print.size
            };
            // GNU compares uintmax_t v with intmax_t threshold:
            // threshold<0 → v <= -threshold; else v >= threshold.
            let pass = if self.opt_threshold < 0 {
                (v as u128) <= (self.opt_threshold.unsigned_abs() as u128)
            } else {
                (v as i128) >= self.opt_threshold as i128
            };
            if pass {
                self.print_size(&dui_to_print, &file);
            }
        }
        ok
    }
}

// ==================================================================
// du_files / du_run — main flow
// ==================================================================

/// du_files(files, bit_flags): traverse each operand.
fn du_files(du: &mut Du, files: &[Vec<u8>], bit_flags_xdev: bool, tight: bool) -> bool {
    let mut ok = true;
    for f in files {
        let mut fts = Fts::open(
            f,
            du.deref_logical,
            du.deref_comfollow,
            bit_flags_xdev,
            tight,
        );
        while let Some(e) = fts.read() {
            if !du.process_file(&mut fts, e) {
                ok = false;
            }
        }
        du.prev_level = 0;
    }
    ok
}

// Long options (pseudo-opts > CHAR_MAX)
const OPT_APPARENT_SIZE: i32 = 0x110000 + 1;
const OPT_EXCLUDE: i32 = 0x110000 + 2;
const OPT_FILES0_FROM: i32 = 0x110000 + 3;
const OPT_HUMAN_SI: i32 = 0x110000 + 4;
const OPT_TIME: i32 = 0x110000 + 5;
const OPT_TIME_STYLE: i32 = 0x110000 + 6;
const OPT_INODES: i32 = 0x110000 + 7;

const LONGOPTS: &[LongOpt] = &[
    LongOpt {
        name: b"all",
        has_arg: 0,
        val: b'a' as i32,
    },
    LongOpt {
        name: b"apparent-size",
        has_arg: 0,
        val: OPT_APPARENT_SIZE,
    },
    LongOpt {
        name: b"block-size",
        has_arg: 1,
        val: b'B' as i32,
    },
    LongOpt {
        name: b"bytes",
        has_arg: 0,
        val: b'b' as i32,
    },
    LongOpt {
        name: b"count-links",
        has_arg: 0,
        val: b'l' as i32,
    },
    LongOpt {
        name: b"dereference",
        has_arg: 0,
        val: b'L' as i32,
    },
    LongOpt {
        name: b"dereference-args",
        has_arg: 0,
        val: b'D' as i32,
    },
    LongOpt {
        name: b"exclude",
        has_arg: 1,
        val: OPT_EXCLUDE,
    },
    LongOpt {
        name: b"exclude-from",
        has_arg: 1,
        val: b'X' as i32,
    },
    LongOpt {
        name: b"files0-from",
        has_arg: 1,
        val: OPT_FILES0_FROM,
    },
    LongOpt {
        name: b"human-readable",
        has_arg: 0,
        val: b'h' as i32,
    },
    LongOpt {
        name: b"inodes",
        has_arg: 0,
        val: OPT_INODES,
    },
    LongOpt {
        name: b"si",
        has_arg: 0,
        val: OPT_HUMAN_SI,
    },
    LongOpt {
        name: b"max-depth",
        has_arg: 1,
        val: b'd' as i32,
    },
    LongOpt {
        name: b"null",
        has_arg: 0,
        val: b'0' as i32,
    },
    LongOpt {
        name: b"no-dereference",
        has_arg: 0,
        val: b'P' as i32,
    },
    LongOpt {
        name: b"one-file-system",
        has_arg: 0,
        val: b'x' as i32,
    },
    LongOpt {
        name: b"separate-dirs",
        has_arg: 0,
        val: b'S' as i32,
    },
    LongOpt {
        name: b"summarize",
        has_arg: 0,
        val: b's' as i32,
    },
    LongOpt {
        name: b"total",
        has_arg: 0,
        val: b'c' as i32,
    },
    LongOpt {
        name: b"threshold",
        has_arg: 1,
        val: b't' as i32,
    },
    // --time has OPTIONAL arg → need has_arg=2 support; emulate via
    // required? GNU: optional_argument → --time alone OK, --time=X.
    // Our GOpt supports has_arg 0/1 only → handle --time specially:
    // give it has_arg=1 would REQUIRE arg — wrong. Patch: use has_arg
    // value 2 and extend process_long? GOpt is shared; check support.
    LongOpt {
        name: b"time",
        has_arg: 2,
        val: OPT_TIME,
    },
    LongOpt {
        name: b"time-style",
        has_arg: 1,
        val: OPT_TIME_STYLE,
    },
    LongOpt {
        name: b"help",
        has_arg: 0,
        val: GETOPT_HELP_CHAR,
    },
    LongOpt {
        name: b"version",
        has_arg: 0,
        val: GETOPT_VERSION_CHAR,
    },
];

const TIME_ARGS: &[&[u8]] = &[b"atime", b"access", b"use", b"ctime", b"status"];
const TIME_TYPES: &[i32] = &[1, 1, 1, 2, 2]; // atime=1 ctime=2 (mtime=0)

const TIME_STYLE_ARGS: &[&[u8]] = &[b"full-iso", b"long-iso", b"iso"];
const TIME_STYLE_TYPES: &[i32] = &[0, 1, 2]; // 0 full 1 long 2 iso

fn xargmatch(
    prog: &[u8],
    opt_name: &[u8],
    arg: &[u8],
    args: &[&[u8]],
    vals: &[i32],
) -> Option<usize> {
    // argmatch: exact match returns immediately; otherwise first
    // prefix match wins unless a later prefix match has a different
    // vallist value (real ambiguity).
    for (i, a) in args.iter().enumerate() {
        if *a == arg {
            return Some(i);
        }
    }
    let mut found: Option<usize> = None;
    let mut ambig = false;
    for (i, a) in args.iter().enumerate() {
        if a.len() >= arg.len() && a.starts_with(arg) {
            match found {
                None => found = Some(i),
                Some(fi) => {
                    if vals.get(fi) != vals.get(i) {
                        ambig = true;
                    }
                }
            }
        }
    }
    if !ambig {
        if let Some(i) = found {
            return Some(i);
        }
    }
    let mut m = prog.to_vec();
    m.extend_from_slice(b": ");
    m.extend_from_slice(if ambig {
        b"ambiguous argument "
    } else {
        b"invalid argument "
    });
    m.extend_from_slice(&quote_locale(arg));
    m.extend_from_slice(b" for ");
    m.extend_from_slice(&quote_locale(opt_name));
    m.push(b'\n');
    m.extend_from_slice(b"Valid arguments are:");
    // argmatch_valid: synonyms (equal vallist entries) share a line.
    let mut last_val: Option<i32> = None;
    for (i, a) in args.iter().enumerate() {
        let v = vals.get(i).copied().unwrap_or(0);
        if last_val != Some(v) {
            m.extend_from_slice(b"\n  - ");
            last_val = Some(v);
        } else {
            m.extend_from_slice(b", ");
        }
        m.extend_from_slice(&quote_locale(a));
    }
    m.push(b'\n');
    stderr_write(&m);
    None
}

fn usage_fail(prog: &[u8]) -> ! {
    let mut m = b"Try '".to_vec();
    m.extend_from_slice(prog);
    m.extend_from_slice(b" --help' for more information.\n");
    stderr_write(&m);
    xexit(1);
}

const HELP_DU: &[u8] = b"Usage: %s [OPTION]... [FILE]...\n  or:  %s [OPTION]... --files0-from=F\nSummarize device usage of the set of FILEs, recursively for directories.\n\nMandatory arguments to long options are mandatory for short options too.\n  -0, --null            end each output line with NUL, not newline\n  -a, --all             write counts for all files, not just directories\n      --apparent-size   print apparent sizes rather than device usage; although\n                          the apparent size is usually smaller, it may be\n                          larger due to holes in ('sparse') files, internal\n                          fragmentation, indirect blocks, and the like\n  -B, --block-size=SIZE  scale sizes by SIZE before printing them; e.g.,\n                           '-BM' prints sizes in units of 1,048,576 bytes;\n                           see SIZE format below\n  -b, --bytes           equivalent to '--apparent-size --block-size=1'\n  -c, --total           produce a grand total\n  -D, --dereference-args  dereference only symlinks that are listed on the\n                          command line\n  -d, --max-depth=N     print the total for a directory (or file, with --all)\n                          only if it is N or fewer levels below the command\n                          line argument;  --max-depth=0 is the same as\n                          --summarize\n      --files0-from=F   summarize device usage of the\n                          NUL-terminated file names specified in file F;\n                          if F is -, then read names from standard input\n  -H                    equivalent to --dereference-args (-D)\n  -h, --human-readable  print sizes in human readable format (e.g., 1K 234M 2G)\n      --inodes          list inode usage information instead of block usage\n  -k                    like --block-size=1K\n  -L, --dereference     dereference all symbolic links\n  -l, --count-links     count sizes many times if hard linked\n  -m                    like --block-size=1M\n  -P, --no-dereference  don't follow any symbolic links (this is the default)\n  -S, --separate-dirs   for directories do not include size of subdirectories\n      --si              like -h, but use powers of 1000 not 1024\n  -s, --summarize       display only a total for each argument\n  -t, --threshold=SIZE  exclude entries smaller than SIZE if positive,\n                          or entries greater than SIZE if negative\n      --time            show time of the last modification of any file in the\n                          directory, or any of its subdirectories\n      --time=WORD       show time as WORD instead of modification time:\n                          atime, access, use, ctime or status\n      --time-style=STYLE  show times using STYLE, which can be:\n                            full-iso, long-iso, iso, or +FORMAT;\n                            FORMAT is interpreted like in 'date'\n  -X, --exclude-from=FILE  exclude files that match any pattern in FILE\n      --exclude=PATTERN    exclude files that match PATTERN\n  -x, --one-file-system    skip directories on different file systems\n      --help        display this help and exit\n      --version     output version information and exit\n";

const VERSION_DU_UTF8: &[u8] = b"du (GNU coreutils) 9.4\nCopyright (C) 2023 Free Software Foundation, Inc.\nLicense GPLv3+: GNU GPL version 3 or later <https://gnu.org/licenses/gpl.html>.\nThis is free software: you are free to change and redistribute it.\nThere is NO WARRANTY, to the extent permitted by law.\n\nWritten by Torbj\xC3\xB6rn Granlund, David MacKenzie, Paul Eggert,
and Jim Meyering.\n";
const VERSION_DU_ASCII: &[u8] = b"du (GNU coreutils) 9.4\nCopyright (C) 2023 Free Software Foundation, Inc.\nLicense GPLv3+: GNU GPL version 3 or later <https://gnu.org/licenses/gpl.html>.\nThis is free software: you are free to change and redistribute it.\nThere is NO WARRANTY, to the extent permitted by law.\n\nWritten by Torbjorn Granlund, David MacKenzie, Paul Eggert,
and Jim Meyering.\n";

fn emit_size_note() {
    out_write_all(b"\nThe SIZE argument is an integer and optional unit (example: 10K is 10*1024).\nUnits are K,M,G,T,P,E,Z,Y,R,Q (powers of 1024) or KB,MB,... (powers of 1000).\nBinary prefixes can be used, too: KiB=K, MiB=M, and so on.\n");
}

fn emit_blocksize_note_du(_prog: &[u8]) {
    out_write_all(b"\nDisplay values are in units of the first available SIZE from --block-size,\nand the DU_BLOCK_SIZE, BLOCK_SIZE and BLOCKSIZE environment variables.\nOtherwise, units default to 1024 bytes (or 512 if POSIXLY_CORRECT is set).\n");
}

fn emit_ancillary_info_du(_prog: &[u8]) {
    // system.h emit_ancillary_info(PROGRAM_NAME): the translation-bugs
    // line is printed unless the LC_MESSAGES locale name starts "en_"
    // (the "C" locale still gets it, for the man page).
    out_write_all(b"\nGNU coreutils online help: <https://www.gnu.org/software/coreutils/>\n");
    let lc = unsafe {
        let p = libc::setlocale(libc::LC_MESSAGES, std::ptr::null());
        if p.is_null() {
            Vec::new()
        } else {
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            std::slice::from_raw_parts(p as *const u8, n).to_vec()
        }
    };
    if !(lc.starts_with(b"en_") || lc.is_empty()) {
        out_write_all(b"Report any translation bugs to <https://translationproject.org/team/>\n");
    }
    out_write_all(b"Full documentation <https://www.gnu.org/software/coreutils/du>\nor available locally via: info '(coreutils) du invocation'\n");
}

pub fn du_run(_prog: &[u8], argv0: &[u8], args: &[Vec<u8>]) -> ! {
    // GNU main: setlocale (LC_ALL, "").
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
    }
    let argv0v = argv0.to_vec();
    let mut du = Du {
        prog: argv0v.clone(),
        opt_all: false,
        apparent_size: false,
        opt_count_all: false,
        hash_all: false,
        opt_nul: false,
        print_grand_total: false,
        opt_separate_dirs: false,
        max_depth: i64::MAX,
        opt_threshold: 0,
        human_opts: 0,
        output_block_size: 0,
        opt_inodes: false,
        opt_time: false,
        time_type: 0,
        time_format: Vec::new(),
        bit_xdev: false,
        deref_logical: false,
        deref_comfollow: false,
        exclude: Exclude::new(),
        di_files: DiSet::new(),
        di_mnt: None,
        dulvl: Vec::new(),
        prev_level: 0,
        tot_dui: DuInfo::default(),
        ok: true,
    };
    let mut summarize_only = false;
    let mut max_depth_specified = false;
    let mut deref_mode = 0u8; // 0 physical 1 comfollow 2 logical
    let mut files_from: Option<Vec<u8>> = None;
    let mut time_style_arg: Option<Vec<u8>> = None;

    // human_options(getenv("DU_BLOCK_SIZE"), &opts, &block_size)
    // GNU ignores the return value for the env-var spec: an invalid
    // DU_BLOCK_SIZE silently falls back to the default block size.
    let du_bs = std::env::var_os("DU_BLOCK_SIZE").map(|v| os_bytes(&v));
    let (_e, opts, bs) = human_options(du_bs.as_deref());
    du.human_opts = opts;
    du.output_block_size = bs;

    let mut g = GOpt::new(args, false, LONGOPTS, b"0abd:chHklmst:xB:DLPSX:");
    let mut ok = true;
    loop {
        match g.step(args, &argv0v) {
            Err(()) => {
                // getopt error already printed; usage(EXIT_FAILURE)
                usage_fail(&argv0v);
            }
            Ok(GStep::Done) => break,
            Ok(GStep::Opt(o)) => {
                let c = o.c;
                match c {
                    GETOPT_HELP_CHAR => {
                        let mut hm = Vec::new();
                        let h = HELP_DU;
                        let mut idx = 0;
                        while idx < h.len() {
                            if h[idx] == b'%' && idx + 1 < h.len() && h[idx + 1] == b's' {
                                hm.extend_from_slice(&argv0v);
                                idx += 2;
                            } else {
                                hm.push(h[idx]);
                                idx += 1;
                            }
                        }
                        out_write_all(&hm);
                        emit_blocksize_note_du(&argv0v);
                        emit_size_note();
                        emit_ancillary_info_du(&argv0v);
                        flush_stdout();
                        xexit(0);
                    }
                    GETOPT_VERSION_CHAR => {
                        // proper_name_lite picks the UTF-8 author name only
                        // when the locale charset is UTF-8.
                        let utf8 = locale_is_utf8();
                        out_write_all(if utf8 {
                            VERSION_DU_UTF8
                        } else {
                            VERSION_DU_ASCII
                        });
                        flush_stdout();
                        xexit(0);
                    }
                    OPT_APPARENT_SIZE => du.apparent_size = true,
                    OPT_HUMAN_SI => {
                        du.human_opts = HUMAN_AUTOSCALE | HUMAN_SI;
                        du.output_block_size = 1;
                    }
                    OPT_EXCLUDE => {
                        let arg = o.optarg.clone().unwrap_or_default();
                        add_exclude(&mut du.exclude, &arg, EXCLUDE_WILDCARDS);
                    }
                    OPT_FILES0_FROM => files_from = o.optarg.clone(),
                    OPT_INODES => du.opt_inodes = true,
                    OPT_TIME => {
                        du.opt_time = true;
                        du.time_type = match &o.optarg {
                            Some(a) => {
                                match xargmatch(&argv0v, b"--time", a, TIME_ARGS, TIME_TYPES) {
                                    Some(i) => TIME_TYPES[i],
                                    None => usage_fail(&argv0v),
                                }
                            }
                            None => 0,
                        };
                    }
                    OPT_TIME_STYLE => time_style_arg = o.optarg.clone(),
                    _ => match c as u8 {
                        b'0' => du.opt_nul = true,
                        b'a' => du.opt_all = true,
                        b'b' => {
                            du.apparent_size = true;
                            du.human_opts = 0;
                            du.output_block_size = 1;
                        }
                        b'c' => du.print_grand_total = true,
                        b'h' => {
                            du.human_opts = HUMAN_AUTOSCALE | HUMAN_SI | HUMAN_BASE_1024;
                            du.output_block_size = 1;
                        }
                        b'k' => {
                            du.human_opts = 0;
                            du.output_block_size = 1024;
                        }
                        b'm' => {
                            du.human_opts = 0;
                            du.output_block_size = 1024 * 1024;
                        }
                        b'l' => du.opt_count_all = true,
                        b's' => summarize_only = true,
                        b'S' => du.opt_separate_dirs = true,
                        b'x' => du.bit_xdev = true,
                        b'P' => deref_mode = 0,
                        b'D' | b'H' => deref_mode = 1,
                        b'L' => deref_mode = 2,
                        b'd' => {
                            let arg = o.optarg.clone().unwrap_or_default();
                            let (v, e2) = xstrtoimax_b0(&arg, b"");
                            if e2 == LOK {
                                max_depth_specified = true;
                                du.max_depth = v;
                            } else {
                                let mut m = b"invalid maximum depth ".to_vec();
                                m.extend_from_slice(&quote_locale(&arg));
                                du.error(0, &m);
                                ok = false;
                            }
                        }
                        b't' => {
                            let arg = o.optarg.clone().unwrap_or_default();
                            let (v, e2) = xstrtoimax_b0(&arg, b"kKmMGTPEZYRQ0");
                            if e2 != LOK {
                                xstrtol_fatal_du(&argv0v, e2, o.oi, b't' as i32, LONGOPTS, &arg);
                            }
                            if v == 0 && arg.first() == Some(&b'-') {
                                du.error(0, b"invalid --threshold argument '-0'");
                                xexit(1);
                            }
                            du.opt_threshold = v;
                        }
                        b'B' => {
                            let arg = o.optarg.clone();
                            let (e2, ho, bs2) = human_options(arg.as_deref());
                            if e2 != LOK {
                                xstrtol_fatal_du(
                                    &argv0v,
                                    e2,
                                    o.oi,
                                    b'B' as i32,
                                    LONGOPTS,
                                    arg.as_deref().unwrap_or(b""),
                                );
                            }
                            du.human_opts = ho;
                            du.output_block_size = bs2;
                        }
                        b'X' => {
                            let arg = o.optarg.clone().unwrap_or_default();
                            if let Err(errno) =
                                add_exclude_file(&mut du.exclude, &arg, EXCLUDE_WILDCARDS, b'\n')
                            {
                                let m = quotef(&arg);
                                du.error(errno, &m);
                                ok = false;
                            }
                        }
                        _ => ok = false,
                    },
                }
            }
        }
    }

    if !ok {
        usage_fail(&argv0v);
    }

    if du.opt_all && summarize_only {
        du.error(0, b"cannot both summarize and show all entries");
        usage_fail(&argv0v);
    }
    if summarize_only && max_depth_specified && du.max_depth == 0 {
        // warning: summarizing is the same as using --max-depth=0
        let mut m = argv0v.clone();
        m.extend_from_slice(b": warning: summarizing is the same as using --max-depth=0\n");
        stderr_write(&m);
    }
    if summarize_only && max_depth_specified && du.max_depth != 0 {
        let mut m = b"warning: summarizing conflicts with --max-depth=".to_vec();
        m.extend_from_slice(du.max_depth.to_string().as_bytes());
        du.error(0, &m);
        usage_fail(&argv0v);
    }
    if summarize_only {
        du.max_depth = 0;
    }

    if du.opt_inodes {
        if du.apparent_size {
            du.error(
                0,
                b"warning: options --apparent-size and -b are ineffective with --inodes",
            );
        }
        du.output_block_size = 1;
    }

    // time style resolution
    if du.opt_time {
        let mut ts: Vec<u8> = match &time_style_arg {
            Some(t) => t.clone(),
            None => {
                let env = std::env::var_os("TIME_STYLE").map(|v| os_bytes(&v));
                match env {
                    None => b"long-iso".to_vec(),
                    Some(t) if t == b"locale" => b"long-iso".to_vec(),
                    Some(mut t) => {
                        if t.first() == Some(&b'+') {
                            if let Some(nl) = t.iter().position(|&c| c == b'\n') {
                                t.truncate(nl);
                            }
                            t
                        } else {
                            // strip posix- prefixes
                            while t.starts_with(b"posix-") {
                                t = t[6..].to_vec();
                            }
                            t
                        }
                    }
                }
            }
        };
        if ts.first() == Some(&b'+') {
            du.time_format = ts[1..].to_vec();
        } else {
            let idx = match xargmatch(
                &argv0v,
                b"time style",
                &ts,
                TIME_STYLE_ARGS,
                TIME_STYLE_TYPES,
            ) {
                Some(i) => i,
                None => usage_fail(&argv0v),
            };
            du.time_format = match TIME_STYLE_TYPES[idx] {
                0 => b"%Y-%m-%d %H:%M:%S.%N %z".to_vec(),
                1 => b"%Y-%m-%d %H:%M".to_vec(),
                _ => b"%Y-%m-%d".to_vec(),
            };
        }
        let _ = &mut ts;
    }

    // operands
    let operands: Vec<Vec<u8>> = g.operands(args).iter().map(|s| s.to_vec()).collect();
    let cwd_only: Vec<Vec<u8>> = vec![b".".to_vec()];

    // files0-from / argv_iter setup
    let mut ai: ArgvIter;
    let mut ai_files_from = false;
    if let Some(ff) = &files_from {
        if !operands.is_empty() {
            let mut m = b"extra operand ".to_vec();
            m.extend_from_slice(&quote_locale(&operands[0]));
            du.error(0, &m);
            let mut m2 = b"file operands cannot be combined with --files0-from\n".to_vec();
            let _ = &mut m2;
            stderr_write(b"file operands cannot be combined with --files0-from\n");
            usage_fail(&argv0v);
        }
        if !(ff == b"-" || reopen_stdin(ff)) {
            let mut m = b"cannot open ".to_vec();
            m.extend_from_slice(&quoteaf(ff));
            m.extend_from_slice(b" for reading");
            // error(EXIT_FAILURE, errno, ...) → exit 1 with errno msg
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            let mut full = argv0v.clone();
            full.push(b':');
            full.push(b' ');
            full.extend_from_slice(&m);
            full.extend_from_slice(b": ");
            full.extend_from_slice(&errno_str(errno));
            full.push(b'\n');
            stderr_write(&full);
            xexit(1);
        }
        ai = ArgvIter::from_stdin();
        ai_files_from = true;
        du.hash_all = true;
    } else {
        let files: &[Vec<u8>] = if operands.is_empty() {
            &cwd_only
        } else {
            &operands
        };
        ai = ArgvIter::from_argv(files);
        du.hash_all = operands.len() > 1 || deref_mode == 2;
    }

    du.deref_logical = deref_mode == 2;
    du.deref_comfollow = deref_mode == 1;

    // tight cycle check when counting all or not hashing all
    let tight = du.opt_count_all || !du.hash_all;

    // main operand loop — one fts traversal per name (like GNU)
    loop {
        match ai.next_name() {
            Err(AiErr::Read) => {
                let mut m = Vec::new();
                m.extend_from_slice(&quotef(if ai_files_from {
                    files_from.as_deref().unwrap_or(b"")
                } else {
                    b""
                }));
                let mut full = argv0v.clone();
                full.extend_from_slice(b": ");
                full.extend_from_slice(&m);
                full.extend_from_slice(b": read error\n");
                // GNU: error(0, errno, "%s: read error", quotef(files_from))
                let mut full2 = argv0v.clone();
                full2.push(b':');
                full2.push(b' ');
                full2.extend_from_slice(&quotef(if ai_files_from {
                    files_from.as_deref().unwrap_or(b"")
                } else {
                    b""
                }));
                full2.extend_from_slice(b": read error: ");
                full2.extend_from_slice(&errno_str(
                    std::io::Error::last_os_error().raw_os_error().unwrap_or(0),
                ));
                full2.push(b'\n');
                let _ = full;
                stderr_write(&full2);
                du.ok = false;
                break;
            }
            Err(_) => xexit(1),
            Ok(None) => break,
            Ok(Some(name)) => {
                let mut skip = false;
                if ai_files_from && files_from.as_deref() == Some(b"-") && name == b"-" {
                    let mut m = b"when reading file names from stdin, no file name of ".to_vec();
                    m.extend_from_slice(&quoteaf(&name));
                    m.extend_from_slice(b" allowed");
                    du.error(0, &m);
                    skip = true;
                }
                if name.is_empty() {
                    if !ai_files_from {
                        du.error(0, b"invalid zero-length file name");
                    } else {
                        let mut m = b"".to_vec();
                        m.extend_from_slice(&quotef(files_from.as_deref().unwrap_or(b"")));
                        m.push(b':');
                        m.extend_from_slice(ai.n_args().to_string().as_bytes());
                        m.extend_from_slice(b": invalid zero-length file name");
                        du.error(0, &m);
                    }
                    skip = true;
                }
                if skip {
                    du.ok = false;
                } else {
                    let one = [name];
                    let bx = du.bit_xdev;
                    if !du_files(&mut du, &one, bx, tight) {
                        du.ok = false;
                    }
                }
            }
        }
    }

    if ai_files_from {
        // GNU: (ferror(stdin) || fclose(stdin) != 0) && ok → fatal.
        // ferror reflects FILE-buffer state; our argv_iter reads fd 0
        // directly so only fclose can fail here.
        let cerr = unsafe { libc::fclose(stdin) };
        if cerr != 0 && du.ok {
            let mut m = b"error reading ".to_vec();
            m.extend_from_slice(&quoteaf(files_from.as_deref().unwrap_or(b"")));
            let mut full = du.prog.clone();
            full.push(b':');
            full.push(b' ');
            full.extend_from_slice(&m);
            stderr_write(&full);
            xexit(1);
        }
    }

    if du.print_grand_total {
        let t = du.tot_dui;
        du.print_size(&t, b"total");
    }

    flush_stdout();
    xexit(if du.ok { 0 } else { 1 });
}

fn reopen_stdin(path: &[u8]) -> bool {
    // freopen(path, "r", stdin): open and dup2 onto fd 0
    let c = match std::ffi::CString::new(path) {
        Ok(c) => c,
        Err(_) => return false,
    };
    unsafe {
        let fd = libc::open(c.as_ptr(), libc::O_RDONLY);
        if fd < 0 {
            return false;
        }
        if libc::dup2(fd, 0) < 0 {
            libc::close(fd);
            return false;
        }
        libc::close(fd);
    }
    true
}

/// xstrtol_fatal: GNU xstrtol-error.c format —
/// "invalid %s%s argument '%s'" / "invalid suffix in %s%s argument '%s'"
/// / "%s%s argument '%s' too large" where %s%s = "--name" or "-c"
/// (oi = longopt index ≥0, or -1/-2 short forms; du passes oi=-1 for
/// short opts → "-t" form via hyphens="-").
fn xstrtol_fatal_du(
    prog: &[u8],
    err: u8,
    opt_idx: i32,
    opt_char: i32,
    longopts: &'static [LongOpt],
    arg: &[u8],
) -> ! {
    let (hyphens, option): (Vec<u8>, Vec<u8>) = if opt_idx >= 0 {
        let name = longopts
            .get(opt_idx as usize)
            .map(|l| l.name.to_vec())
            .unwrap_or_default();
        (b"--".to_vec(), name)
    } else {
        // opt_idx -1 → "-"; -2 → "" (not used by du)
        let h = if opt_idx == -2 {
            Vec::new()
        } else {
            b"-".to_vec()
        };
        (h, vec![opt_char as u8])
    };
    let mut m = prog.to_vec();
    m.extend_from_slice(b": ");
    // suffix-with-overflow shares the suffix message
    let suffix = err & LSFX != 0;
    let overflow_only = err == LOVER || (err & LOVER != 0 && !suffix);
    if suffix {
        m.extend_from_slice(b"invalid suffix in ");
    } else if overflow_only {
        // "%s%s argument '%s' too large" — option first
        m.extend_from_slice(&hyphens);
        m.extend_from_slice(&option);
        m.extend_from_slice(b" argument '");
        m.extend_from_slice(arg);
        m.extend_from_slice(b"' too large");
    } else {
        m.extend_from_slice(b"invalid ");
    }
    if !overflow_only {
        m.extend_from_slice(&hyphens);
        m.extend_from_slice(&option);
        m.extend_from_slice(b" argument '");
        m.extend_from_slice(arg);
        m.extend_from_slice(b"'");
    }
    m.push(b'\n');
    stderr_write(&m);
    xexit(1);
}
