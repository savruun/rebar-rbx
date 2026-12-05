use std::time::Duration;

use clap::builder::styling;
use inquire::ui::{Color, ErrorMessageRenderConfig, RenderConfig, StyleSheet, Styled};

/// theme accent #6D3BE8, the middle logo layer. the only place the colour lives, everything derives from it.
pub const ACCENT: (u8, u8, u8) = (0x6D, 0x3B, 0xE8);

/// pale lavender #D4C2FF, the bright band in the middle of the splash art.
pub const SHEEN: (u8, u8, u8) = (0xD4, 0xC2, 0xFF);

/// indigo #5727C8, the dark edges of the splash art.
pub const INDIGO: (u8, u8, u8) = (0x57, 0x27, 0xC8);

/// a colour triple as a crossterm colour, for `Stylize::with`.
pub fn rgb((r, g, b): (u8, u8, u8)) -> crossterm::style::Color {
    crossterm::style::Color::Rgb { r, g, b }
}

pub fn accent() -> crossterm::style::Color {
    rgb(ACCENT)
}

/** Styles clap's help/usage/error output to match the prompt theme. plain
section headers, accent command/flag names, dimmed placeholders. */
pub fn help_styles() -> styling::Styles {
    let (r, g, b) = ACCENT;
    let accent = styling::Style::new().fg_color(Some(styling::RgbColor(r, g, b).into()));
    let dimmed = styling::Style::new().fg_color(Some(styling::AnsiColor::BrightBlack.into()));

    styling::Styles::styled()
        // section headers like "Usage:" and "Commands:"
        .header(styling::Style::new())
        .usage(styling::Style::new())
        // command/flag/value names as typed literally
        .literal(accent)
        // metavariables like <COMMAND>
        .placeholder(dimmed)
        // clap's own parse errors and valid/invalid value hints
        .error(accent)
        .valid(accent)
        .invalid(dimmed)
}

/// ends a colour run, back to the terminal's own foreground.
pub const RESET: &str = "\x1b[0m";

/// truecolor foreground escape for an rgb triple.
pub fn fg((r, g, b): (u8, u8, u8)) -> String {
    format!("\x1b[38;2;{r};{g};{b}m")
}

/// whether stdout is a terminal, so output is for a person rather than a pipe.
pub fn is_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdout().is_terminal()
}

/** whether output carries colour. NO_COLOR set means no, whatever else is
set. FORCE_COLOR set to anything but `0` means yes, for a CI log that
renders colour though it is no terminal. with neither, a terminal gets
colour and a pipe or a file gets none. read once: the answer holds for the
run. `sys::process` applies the terminal half to the commands scripts run. */
pub fn want_color() -> bool {
    static COLOR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *COLOR.get_or_init(|| {
        let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        color_for(
            set("NO_COLOR").is_some(),
            set("FORCE_COLOR").map(|value| value != "0"),
            is_terminal(),
        )
    })
}

fn color_for(no_color: bool, force_color: Option<bool>, terminal: bool) -> bool {
    !no_color && force_color.unwrap_or(terminal)
}

/** crossterm's `Stylize` behind [`want_color`]. crossterm writes its
escapes wherever the text goes, so a CI log, a pipe and a file all got
`\x1b[38;2;109;59;232m` around each ✓. the methods have crossterm's names,
so a file styles its text by importing this trait in place of that one. */
pub trait Stylize: std::fmt::Display + Sized {
    /// the text with no style yet, the start of each chain.
    fn stylize(self) -> Painted<Self> {
        Painted(crossterm::style::StyledContent::new(
            crossterm::style::ContentStyle::new(),
            self,
        ))
    }
    fn with(self, color: crossterm::style::Color) -> Painted<Self> {
        self.stylize().with(color)
    }
    fn bold(self) -> Painted<Self> {
        self.stylize().bold()
    }
    fn dark_grey(self) -> Painted<Self> {
        self.stylize().dark_grey()
    }
    fn red(self) -> Painted<Self> {
        self.stylize().red()
    }
    fn yellow(self) -> Painted<Self> {
        self.stylize().yellow()
    }
}

impl Stylize for &str {}
impl Stylize for String {}
impl Stylize for &String {}
impl Stylize for char {}

/// styled text that prints its style only when [`want_color`] says so.
#[derive(Clone)]
pub struct Painted<D: std::fmt::Display>(crossterm::style::StyledContent<D>);

impl<D: std::fmt::Display> Painted<D> {
    pub fn with(self, color: crossterm::style::Color) -> Self {
        Painted(crossterm::style::Stylize::with(self.0, color))
    }
    pub fn bold(self) -> Self {
        Painted(crossterm::style::Stylize::bold(self.0))
    }
    pub fn dark_grey(self) -> Self {
        Painted(crossterm::style::Stylize::dark_grey(self.0))
    }
    pub fn red(self) -> Self {
        Painted(crossterm::style::Stylize::red(self.0))
    }
    pub fn yellow(self) -> Self {
        Painted(crossterm::style::Stylize::yellow(self.0))
    }

    fn render(&self, color: bool, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if color {
            write!(f, "{}", self.0)
        } else {
            // as crossterm writes it: a width on the outer `{}` pads neither form
            write!(f, "{}", self.0.content())
        }
    }
}

impl<D: std::fmt::Display> std::fmt::Display for Painted<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.render(want_color(), f)
    }
}

/// terminal width. COLUMNS wins, then the tty, then a sane default.
pub fn term_width() -> usize {
    if let Some(columns) = std::env::var("COLUMNS")
        .ok()
        .and_then(|value| value.parse().ok())
    {
        return columns;
    }
    crossterm::terminal::size().map_or(100, |(columns, _)| columns as usize)
}

/// visible width of a line, ansi escapes discounted.
pub fn visible_width(line: &str) -> usize {
    let mut width = 0;
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character == '\x1b' {
            // skip to the end of the escape, they all finish at 'm' here
            for escape in characters.by_ref() {
                if escape == 'm' {
                    break;
                }
            }
        } else {
            width += 1;
        }
    }
    width
}

/** clap styling that only bolds. for help text something else paints, where
clap's own colours would fight the gradient. */
pub fn bold_styles() -> styling::Styles {
    let bold = styling::Style::new().bold();
    styling::Styles::styled()
        .header(bold)
        .usage(bold)
        .literal(bold)
        .placeholder(styling::Style::new())
        .error(bold)
        .valid(bold)
        .invalid(styling::Style::new())
}

/** `text` with each control character written as an escape, `\u{1b}` in
place of ESC. registry, package and API text reaches the terminal in errors
and warnings. a raw ESC there can rewrite lines, set the clipboard (OSC 52)
or hide a link (OSC 8). the bidi controls get the same escape, since they
reorder the text after them. newlines and tabs stay, multi-line errors use
them. */
pub fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        let bidi = matches!(
            character,
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        );
        if bidi || (character.is_control() && !matches!(character, '\n' | '\t')) {
            out.extend(character.escape_unicode());
        } else {
            out.push(character);
        }
    }
    out
}

/** `text` as one line of output with no control character. a pass name
or a Roblox error message is text that someone else wrote. an escape
sequence there rewrites the lines around it, and a line break starts a
line that reads as a line from rebar. */
pub fn one_line(text: &str) -> String {
    strip_controls(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/** `text` with no escape sequence and no control character but the line
break, for outside text that rebar prints as its own output. [`printable`]
shows a control as an escape. this drops the whole sequence, so `ESC [2K`
leaves no `[2K` behind. a tab becomes a space, and the bidi controls go
too. */
pub fn strip_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\n' => out.push('\n'),
            '\t' => out.push(' '),
            // a lone ESC goes, and the text after it stays
            '\u{1b}' => match chars.next_if(|c| matches!(c, ' '..='~')) {
                Some('[') => skip_csi(&mut chars),
                Some(']' | 'P' | 'X' | '^' | '_') => skip_string(&mut chars),
                // intermediates, then one final character
                Some(' '..='/') => {
                    while chars.next_if(|c| matches!(c, ' '..='/')).is_some() {}
                    chars.next_if(|c| matches!(c, '0'..='~'));
                }
                // a two-character escape, such as ESC c (reset)
                _ => {}
            },
            '\u{9b}' => skip_csi(&mut chars),
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => skip_string(&mut chars),
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            character if character.is_control() => {}
            character => out.push(character),
        }
    }
    out
}

/// a CSI sequence: parameters and intermediates, then a final byte.
fn skip_csi(chars: &mut std::iter::Peekable<impl Iterator<Item = char>>) {
    while chars.next_if(|c| matches!(c, ' '..='?')).is_some() {}
    chars.next_if(|c| matches!(c, '@'..='~'));
}

/// an OSC, DCS, SOS, PM or APC string: up to BEL or the string terminator.
fn skip_string(chars: &mut std::iter::Peekable<impl Iterator<Item = char>>) {
    while let Some(character) = chars.next() {
        match character {
            '\u{7}' | '\u{9c}' => return,
            '\u{1b}' => {
                chars.next_if_eq(&'\\');
                return;
            }
            _ => {}
        }
    }
}

pub fn print_error(message: &str) {
    eprintln!("{}", format!("✗ {}", printable(message)).with(accent()));
}

/** the "✓ message" line print_success emits, as a string so progress bars
can `bar.println(...)` it without fighting stdout. */
pub fn success_line(message: &str) -> String {
    format!("{} {message}", "✓".with(accent()))
}

/// accent "✓" followed by the message, to stdout.
pub fn print_success(message: &str) {
    println!("{}", success_line(message));
}

/** Section heading for a list with more than one kind of thing in it. `hint`
is dimmed and follows the name, so the category reads first and how to act on
it is still there without a second line. */
pub fn print_heading(heading: &str, hint: &str) {
    println!("\n{heading} {}", hint.dark_grey());
}

/// accent spinner, self-ticking, the caller finishes or clears it.
pub fn spinner(message: &str) -> indicatif::ProgressBar {
    let template = format!("{} {{msg}}", "{spinner}".with(accent()));
    let style =
        indicatif::ProgressStyle::with_template(&template).expect("spinner template is valid");

    let spinner = indicatif::ProgressBar::new_spinner();
    spinner.set_style(style);
    spinner.set_message(message.to_string());
    spinner.enable_steady_tick(Duration::from_millis(80));
    spinner
}

/// "" for one, "s" for anything else.
pub fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// "<1ms", "142ms", "1.42s", or "1m 12s" depending on magnitude.
pub fn format_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis < 1 {
        "<1ms".to_string()
    } else if millis < 1_000 {
        format!("{millis}ms")
    } else if millis < 60_000 {
        format!("{}.{:02}s", millis / 1_000, millis % 1_000 / 10)
    } else {
        let secs = duration.as_secs();
        format!("{}m {}s", secs / 60, secs % 60)
    }
}

/// whether the environment variable `name` is on: set, and not empty, `0` or `false`.
pub fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| value_on(&value))
}

fn value_on(value: &str) -> bool {
    !(value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false"))
}

/** whether rebar may ask a question. no terminal on stdin can answer one,
and a CI job sets `CI` and has nobody to answer, also when it gives the
job a terminal. */
pub fn can_prompt() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && !env_on("CI")
}

/// dimmed "Done in 142ms" line.
pub fn print_elapsed(duration: Duration) {
    println!(
        "{}",
        format!("Done in {}", format_duration(duration)).dark_grey()
    );
}

pub fn render_config() -> RenderConfig<'static> {
    let (r, g, b) = ACCENT;
    let accent = Color::rgb(r, g, b);

    RenderConfig::default_colored()
        // "?" while a question is pending, "✓" once answered
        .with_prompt_prefix(Styled::new("?").with_fg(Color::DarkGrey))
        .with_answered_prompt_prefix(Styled::new("✓").with_fg(accent))
        // the value being typed / the answer shown after confirming
        .with_text_input(StyleSheet::new().with_fg(Color::White))
        .with_answer(StyleSheet::new().with_fg(accent))
        // dimmed description line below each prompt
        .with_help_message(StyleSheet::new().with_fg(Color::DarkGrey))
        // the inline "(default)" hint
        .with_default_value(StyleSheet::new().with_fg(Color::DarkGrey))
        // ">" cursor and highlighted row in select lists
        .with_highlighted_option_prefix(Styled::new(">").with_fg(accent))
        .with_selected_option(Some(StyleSheet::new().with_fg(accent)))
        // validation errors below a prompt, inquire's default prefix is "#"
        .with_error_message(
            ErrorMessageRenderConfig::default_colored()
                .with_prefix(Styled::new("✗").with_fg(accent))
                .with_message(StyleSheet::new().with_fg(accent)),
        )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        ACCENT, Painted, RESET, Stylize, accent, color_for, fg, format_duration, printable,
        strip_controls, value_on, visible_width,
    };

    #[test]
    fn an_environment_switch_is_off_for_empty_zero_and_false() {
        for off in ["", "0", "false", "FALSE"] {
            assert!(!value_on(off), "{off:?}");
        }
        for on in ["1", "true", "yes", "woodpecker"] {
            assert!(value_on(on), "{on:?}");
        }
    }

    #[test]
    fn sub_millisecond_floors_to_less_than_one() {
        assert_eq!(format_duration(Duration::ZERO), "<1ms");
        assert_eq!(format_duration(Duration::from_micros(999)), "<1ms");
    }

    #[test]
    fn milliseconds_up_to_a_second() {
        assert_eq!(format_duration(Duration::from_millis(1)), "1ms");
        assert_eq!(format_duration(Duration::from_millis(142)), "142ms");
        assert_eq!(format_duration(Duration::from_millis(999)), "999ms");
    }

    #[test]
    fn seconds_with_two_decimals() {
        assert_eq!(format_duration(Duration::from_millis(1_000)), "1.00s");
        assert_eq!(format_duration(Duration::from_millis(1_420)), "1.42s");
        assert_eq!(format_duration(Duration::from_millis(59_999)), "59.99s");
    }

    #[test]
    fn minutes_and_seconds() {
        assert_eq!(format_duration(Duration::from_secs(60)), "1m 0s");
        assert_eq!(format_duration(Duration::from_secs(72)), "1m 12s");
        assert_eq!(format_duration(Duration::from_secs(3_599)), "59m 59s");
    }

    #[test]
    fn width_is_measured_in_visible_characters() {
        assert_eq!(visible_width("abc"), 3);
        assert_eq!(visible_width(""), 0);
        // a painted line measures as what the terminal shows, not what it stores
        assert_eq!(visible_width("\x1b[38;2;230;16;72mab\x1b[0mc"), 3);
        assert_eq!(visible_width(&format!("{}x{RESET}", fg(ACCENT))), 1);
    }

    #[test]
    fn printable_escapes_control_characters_but_keeps_lines() {
        assert_eq!(printable("a\nb\tc"), "a\nb\tc");
        assert_eq!(printable("é ✓"), "é ✓");
        assert_eq!(
            printable("\x1b]8;;https://evil\x1b\\x\r\u{7f}\u{85}"),
            r"\u{1b}]8;;https://evil\u{1b}\x\u{d}\u{7f}\u{85}"
        );
    }

    /** outside text that rebar prints as its own line. no sequence in it
    may move the cursor, clear the screen, set the clipboard or draw over
    the line. */
    #[test]
    fn strip_controls_drops_whole_escape_sequences() {
        assert_eq!(strip_controls("one\r\ntwo\tthree"), "one\ntwo three");
        assert_eq!(strip_controls("é ✓ 👩\u{200d}💻"), "é ✓ 👩\u{200d}💻");
        assert_eq!(
            strip_controls("a\x1b[2K\x1b[1A\x1b[2J\x1b[31mb\u{9b}0mc"),
            "abc"
        );
        assert_eq!(strip_controls("x\x1b]52;c;ZXZpbA==\x07y"), "xy");
        assert_eq!(
            strip_controls("\x1b]8;;https://evil\x1b\\link\x1b]8;;\x1b\\"),
            "link"
        );
        assert_eq!(strip_controls("a\u{9d}0;title\u{9c}b"), "ab");
        assert_eq!(strip_controls("bad\rgood\u{8}!\u{7f}"), "badgood!");
        assert_eq!(strip_controls("a\x1bcb\x1b(Bc"), "abc");
        assert_eq!(strip_controls("a\u{202e}gkp/live\u{202c}b"), "agkp/liveb");
        assert_eq!(strip_controls("a\x1b"), "a");
        assert_eq!(strip_controls("a\x1b[\nb"), "a\nb");
    }

    /** a bidi control reorders the text after it, so `evil/pkg` with an
    override can read as another name or hide part of a warning. */
    #[test]
    fn printable_escapes_bidi_controls() {
        assert_eq!(
            printable("a\u{202e}gkp/live\u{202c} b\u{2066}c\u{2069} d\u{200e}e\u{200f}"),
            r"a\u{202e}gkp/live\u{202c} b\u{2066}c\u{2069} d\u{200e}e\u{200f}"
        );
        for character in ('\u{202a}'..='\u{202e}').chain('\u{2066}'..='\u{2069}') {
            assert_eq!(
                printable(&character.to_string()),
                character.escape_unicode().to_string()
            );
        }
        // the joiners and other format characters are text, emoji use them
        assert_eq!(printable("👩\u{200d}💻"), "👩\u{200d}💻");
    }

    #[test]
    fn colour_follows_no_color_then_force_color_then_the_terminal() {
        // (NO_COLOR set, FORCE_COLOR, terminal) -> colour
        assert!(color_for(false, None, true));
        assert!(!color_for(false, None, false), "a pipe gets no escapes");
        assert!(color_for(false, Some(true), false), "a CI log can ask");
        assert!(!color_for(false, Some(false), true));
        assert!(!color_for(true, Some(true), true), "NO_COLOR wins");
    }

    #[test]
    fn painted_text_keeps_its_escapes_for_a_terminal_only() {
        struct As<'a>(&'a Painted<&'static str>, bool);
        impl std::fmt::Display for As<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.render(self.1, f)
            }
        }
        let painted = "ok".with(accent()).bold();
        assert_eq!(As(&painted, false).to_string(), "ok");
        let coloured = As(&painted, true).to_string();
        assert!(
            coloured.contains('\x1b') && coloured.contains("ok"),
            "{coloured:?}"
        );
        // a width pads neither form, so a table lines up the same either way
        assert_eq!(format!("{:>6}", As(&painted, false)), "ok");
    }
}
