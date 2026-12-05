use clap::{CommandFactory, Parser};
use rebar::cli::{Cli, Command};
use rebar::{art, commands, ui};

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();

    if args.len() == 1
        || matches!(
            args.get(1).and_then(|a| a.to_str()),
            Some("-h" | "--help" | "help")
        ) && args.len() == 2
    {
        print_root_help();
        return;
    }

    let cli = Cli::try_parse_from(&args).unwrap_or_else(|err| report_parse_error(err));
    let result = match &cli.command {
        Command::Init { project } => commands::init(project),
        Command::Plan { scope, offline } => commands::plan(scope, *offline),
        Command::Sync {
            scope,
            target,
            expected_price,
            yes,
            workers,
        } => commands::sync(scope, *target, *expected_price, *yes, *workers),
        Command::Check { scope } => commands::check(scope),
        Command::Import { scope } => commands::import(scope),
        Command::Watch { scope, target } => commands::watch(scope, *target),
        Command::Login { env } => commands::login(env.as_deref()),
        Command::Logout { env } => commands::logout(env.as_deref()),
        Command::Doctor { scope } => commands::doctor(scope),
        Command::Upload {
            file,
            scope,
            user,
            group,
            no_bleed,
            link,
            expected_price,
        } => commands::upload(
            file,
            scope,
            *user,
            *group,
            *no_bleed,
            *link,
            *expected_price,
        ),
        Command::Migrate { scope, lockfile } => commands::migrate(scope, lockfile),
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            ui::print_error(&error.to_string());
            std::process::exit(1);
        }
    }
}

fn print_root_help() {
    use std::io::Write;

    /// columns between the logo and the help text.
    const GAP: usize = 3;
    /// narrower than this beside the logo and the help wraps into soup, so stack instead.
    const HELP_MIN: usize = 50;

    /* the art is for a person looking at a terminal. redirected, `rebar --help`
    is being read by something -- a pager or a grep --
    and a logo down the left of every line is in its way. colour is gated
    separately, so NO_COLOR in a terminal still gets the layout, unpainted. */
    let color = ui::want_color();
    let logo = art::logo(color);
    let logo_lines: Vec<&str> = logo.lines().collect();
    let logo_width = logo_lines
        .iter()
        .map(|line| ui::visible_width(line))
        .max()
        .unwrap_or(0);

    let width = ui::term_width();
    let side_by_side = ui::is_terminal() && width >= logo_width + GAP + HELP_MIN;
    let help_width = if side_by_side {
        (width - logo_width - GAP).min(80)
    } else {
        width.min(100)
    };

    /* bold only: the gradient below paints every line, and clap's own accent
    colours would fight it */
    let rendered = Cli::command()
        .styles(ui::bold_styles())
        .term_width(help_width)
        .render_help();
    let help = if color {
        rendered.ansi().to_string()
    } else {
        rendered.to_string()
    };
    let help_lines: Vec<&str> = help.lines().collect();

    let mut out = String::new();
    if side_by_side {
        let rows = logo_lines.len().max(help_lines.len());
        // centre the shorter column against the taller one
        let logo_top = (rows - logo_lines.len()) / 2;
        let help_top = (rows - help_lines.len()) / 2;

        for row in 0..rows {
            let logo_line = row
                .checked_sub(logo_top)
                .and_then(|index| logo_lines.get(index).copied())
                .unwrap_or("");
            let help_line = row
                .checked_sub(help_top)
                .and_then(|index| help_lines.get(index).copied())
                .unwrap_or("");

            out.push_str(logo_line);
            for _ in 0..logo_width - ui::visible_width(logo_line) + GAP {
                out.push(' ');
            }
            push_help_line(&mut out, help_line, row, rows, color);
            // no trailing whitespace on rows the help doesn't reach
            while out.ends_with(' ') {
                out.pop();
            }
            out.push('\n');
        }
    } else {
        // a narrow terminal still gets the logo, stacked above its help
        if ui::is_terminal() {
            out.push_str(&logo);
            out.push_str("\n\n");
        }
        let rows = help_lines.len();
        for (row, line) in help_lines.iter().enumerate() {
            push_help_line(&mut out, line, row, rows, color);
            out.push('\n');
        }
    }

    // a closed pipe (`rebar | head`) is not an error
    if let Err(err) = std::io::stdout().write_all(out.as_bytes())
        && err.kind() != std::io::ErrorKind::BrokenPipe
    {
        ui::print_error(&err.to_string());
        std::process::exit(1);
    }
}

/** appends one help line in its row's gradient colour. clap's bold markers
reset the colour as they close, so the colour is reapplied after each one or
the rest of the line would fall back to the terminal's own. */
fn push_help_line(out: &mut String, line: &str, row: usize, rows: usize, color: bool) {
    if !color || line.is_empty() {
        out.push_str(line);
        return;
    }
    let paint = ui::fg(art::row_color(row, rows));
    let repainted = line.replace(ui::RESET, &format!("{}{paint}", ui::RESET));
    out.push_str(&paint);
    out.push_str(&repainted);
    out.push_str(ui::RESET);
}

/** Reports a clap parse failure, restyling its hardcoded "error: <message>"
line as an accent "✗ <message>" while keeping the styled usage/tip lines
below. Exits rather than returning. */
fn report_parse_error(err: clap::Error) -> ! {
    let plain = err.render().to_string();
    // help and version output pass through clap untouched.
    let Some(rest) = plain.strip_prefix("error: ") else {
        err.exit()
    };

    // clap starts messages lowercase, capitalize to match our own errors.
    let message = rest.lines().next().unwrap_or(rest);
    let mut chars = message.chars();

    let capitalized = match chars.next() {
        Some(first) => first.to_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    };

    ui::print_error(&capitalized);

    // the usage and tip lines keep clap's styling where output carries colour
    let styled = if ui::want_color() {
        err.render().ansi().to_string()
    } else {
        plain.clone()
    };
    if let Some((_error_line, extra)) = styled.split_once('\n') {
        /* clap renders suggestions as "tip: a similar subcommand
        exists". drop the "tip:" label and recapitalize. */
        let extra = extra
            .replace("tip:", "")
            .replace(" a similar", "A similar")
            .replace(" some similar", "Some similar");
        eprint!("{extra}");
    }

    // usage errors exit 2, matching clap.
    std::process::exit(2)
}
