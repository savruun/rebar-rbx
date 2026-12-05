/*! the logo as ascii art, and the brand gradient it and the help text are
painted with.

regenerate from assets/rebar.png with scripts/logo.py if the mark changes:
`python3 scripts/logo.py crates/rebar/src/assets/rebar.png 26 14`. the mark is three
stacked layers. its alpha carries the gaps between them, so the art places
none by hand. 14 rows stretch the mark a little, but at its true 12 rows
the gaps blur shut. */

use crate::ui::{INDIGO, RESET, SHEEN, fg};

/// the logo, painted with the gradient unless `color` is off.
pub fn logo(color: bool) -> String {
    render_gradient(LOGO, color)
}

/** the gradient colour of one row: indigo at the top and bottom, pale
sheen in the middle. the bright band across the centre reads as a
holographic highlight.

the help text beside the logo uses the same ramp for the same row, so the
band runs across both columns. */
pub fn row_color(row: usize, rows: usize) -> (u8, u8, u8) {
    let last = rows.saturating_sub(1).max(1) as i32;
    let position = row.min(rows.saturating_sub(1)) as i32 * 1000 / last; // 0..=1000
    let light = 500 - (position - 500).abs(); // 0 at the edges, 500 in the middle
    let mix =
        |dark: u8, bright: u8| (dark as i32 + (bright as i32 - dark as i32) * light / 500) as u8;
    (
        mix(INDIGO.0, SHEEN.0),
        mix(INDIGO.1, SHEEN.1),
        mix(INDIGO.2, SHEEN.2),
    )
}

/** paints art with the row gradient, dimming each character by how much ink
it stands for, so the ramp reads as shading rather than a flat silhouette. */
fn render_gradient(art: &str, color: bool) -> String {
    let art = art.trim_matches('\n');
    if !color {
        return art.to_string();
    }

    /// how solid a ramp character is, as a percentage of the row's colour.
    fn density(character: char) -> Option<u16> {
        match character {
            '.' => Some(45),
            ':' | '-' => Some(60),
            '=' | '+' => Some(78),
            '*' | '#' => Some(92),
            '%' | '@' => Some(100),
            _ => None,
        }
    }

    let lines: Vec<&str> = art.lines().collect();
    let rows = lines.len();
    let mut out = String::with_capacity(art.len() * 3);
    let mut painted: Option<(u8, u8, u8)> = None;

    for (row, line) in lines.iter().enumerate() {
        let (r, g, b) = row_color(row, rows);
        for character in line.chars() {
            // one escape per run of same-coloured characters, not per character
            let want = density(character).map(|percent| {
                let scale = |value: u8| (value as u16 * percent / 100) as u8;
                (scale(r), scale(g), scale(b))
            });
            if want != painted {
                match want {
                    Some(rgb) => out.push_str(&fg(rgb)),
                    None => out.push_str(RESET),
                }
                painted = want;
            }
            out.push(character);
        }
        if painted.is_some() {
            out.push_str(RESET);
            painted = None;
        }
        out.push('\n');
    }
    out.pop(); // the art carries no trailing newline
    out
}

pub const LOGO: &str = r#"
          -*@@*-
      .=#@@@@@@@@#=.
   :+%@@@@@@@@@@@@@@%+:
:*%@@@@@@@@@@@@@@@@@@@@%+:
-*@@@@@@@@@@@@@@@@@@@@@@*-
   :+%@@@@@@@@@@@@@@%+:
=#@@*-.-*@@@@@@@@*-.-*@@#=
:+%@@@@#=::+%%+::=#@@@@%+:
   .=#@@@@@*--*%@@@@#=.
-*@@*-.-*%@@@@@@@*-.-*@@*-
-*@@@@@#=..=##+:.=#@@@@@*-
   :+%@@@@%+--+%@@@@%+:
      .=#@@@@@@@@#=.
          -*@@*-
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gradient_is_dark_at_the_edges_and_light_in_the_middle() {
        let rows = 15;
        assert_eq!(row_color(0, rows), INDIGO);
        assert_eq!(row_color(rows - 1, rows), INDIGO);
        assert_eq!(row_color(rows / 2, rows), SHEEN);

        // it brightens to the middle, then darkens the same way
        let reds: Vec<u8> = (0..rows).map(|row| row_color(row, rows).0).collect();
        assert!(reds[..=rows / 2].windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(reds[rows / 2..].windows(2).all(|pair| pair[0] >= pair[1]));
        assert_eq!(row_color(3, rows), row_color(rows - 4, rows));
    }

    #[test]
    fn a_single_row_and_an_empty_ramp_do_not_divide_by_zero() {
        assert_eq!(row_color(0, 1), INDIGO);
        // rows past the end clamp rather than running off the ramp
        assert_eq!(row_color(99, 4), row_color(3, 4));
    }

    #[test]
    fn without_color_the_art_comes_through_untouched() {
        let plain = logo(false);
        assert_eq!(plain, LOGO.trim_matches('\n'));
        assert!(!plain.contains('\x1b'));
    }

    #[test]
    fn the_logo_fits_the_column_it_is_laid_out_in() {
        let plain = logo(false);
        let lines: Vec<&str> = plain.lines().collect();

        assert!(!lines.is_empty());
        // the layout reserves this much for the logo, see main::print_root_help
        assert!(
            lines.iter().all(|line| line.chars().count() <= 26),
            "the art must stay within 26 columns"
        );
        // no trailing blanks: they would show up as stray padding in the layout
        assert!(lines.iter().all(|line| !line.ends_with(' ')));
        assert!(
            lines
                .iter()
                .flat_map(|line| line.chars())
                .all(|c| " .:-=+*#%@".contains(c)),
            "the art may only use the density ramp"
        );
    }

    #[test]
    fn painting_wraps_every_drawn_character_and_resets_each_row() {
        let painted = logo(true);
        // the leading indent stays bare, the colour opens at the first ink
        let first_line = painted.lines().next().expect("the art has rows");
        let escape = first_line.find('\x1b').expect("the row is painted");
        let ink = first_line
            .find(|c| ".:-=+*#%@".contains(c))
            .expect("the row draws something");
        assert!(escape < ink, "colour opens before the first ink");
        for line in painted.lines() {
            assert!(
                line.ends_with(RESET),
                "each row closes its colour: {line:?}"
            );
        }
        // spaces stay unpainted, so the terminal's own background shows through
        assert_eq!(painted.lines().count(), logo(false).lines().count());
    }
}
