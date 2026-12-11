//! Draws one screen. Everything is plain text in bordered panels, so it also prints cleanly with `--print`.

use chrono::NaiveDate;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::data::{Data, View};

const ACCENT: Color = Color::Cyan;
const BAR: Color = Color::Green;
const DIM: Color = Color::DarkGray;
const HEAT: [Color; 4] = [Color::Rgb(14, 68, 41), Color::Rgb(0, 109, 50), Color::Rgb(38, 166, 65), Color::Rgb(57, 211, 83)];

fn panel(title: &str) -> Block<'static> {
    Block::bordered().border_style(Style::new().fg(DIM)).title(Span::from(format!(" {title} ")).fg(ACCENT).bold())
}

fn short(date: NaiveDate) -> String {
    date.format("%b %d").to_string()
}

/// Cuts to `width` characters, keeping the end (the file name matters more than the folders).
fn fit(text: &str, width: usize) -> String {
    let n = text.chars().count();
    if n <= width {
        format!("{text:<width$}")
    } else {
        let tail: String = text.chars().skip(n - width.saturating_sub(1)).collect();
        format!("…{tail}")
    }
}

pub fn draw(f: &mut Frame, data: &Data, view: &View) {
    let [header, top, bottom, footer] =
        Layout::vertical([Constraint::Length(1), Constraint::Percentage(50), Constraint::Fill(1), Constraint::Length(1)]).areas(f.area());
    let [chart, keys] = Layout::horizontal([Constraint::Percentage(60), Constraint::Fill(1)]).areas(top);
    let [files, heat] = Layout::horizontal([Constraint::Percentage(55), Constraint::Fill(1)]).areas(bottom);

    let scope = if data.multi() { format!("{} repos in {}", data.repos.len(), data.root.display()) } else { data.repos[0].clone() };
    f.render_widget(
        Line::from(vec![
            " git-stats ".fg(Color::Black).bg(BAR).bold(),
            format!("  {scope}").into(),
            format!(" │ {} days │ ", view.days).fg(DIM),
            format!("{} commits", view.total).bold(),
            format!(" +{}", view.added).fg(BAR),
            format!(" −{}", view.deleted).fg(Color::Red),
            format!(" │ {} active days", view.active_days).fg(DIM),
        ]),
        header,
    );

    draw_chart(f, chart, view);
    draw_keys(f, keys, data, view);
    draw_files(f, files, view);
    draw_heat(f, heat, view);

    let mut keys_help = vec![" q".fg(BAR).bold(), " quit   ".into(), "←/→".fg(BAR).bold(), " period (7/30/90/365)   ".into(), "r".fg(BAR).bold(), " reload".into()];
    if !data.skipped.is_empty() {
        keys_help.push(format!("   could not read: {}", data.skipped.join(", ")).fg(Color::Yellow));
    }
    f.render_widget(Line::from(keys_help), footer);
}

fn draw_chart(f: &mut Frame, area: Rect, view: &View) {
    let unit = if view.weekly { "week" } else { "day" };
    let max = view.buckets.iter().map(|b| b.1).max().unwrap_or(0);
    let block = panel(&format!("Commits per {unit}")).title_top(Line::from(format!(" max {max} ")).right_aligned().fg(DIM));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height < 2 || inner.width == 0 || view.buckets.is_empty() {
        return;
    }

    // each bucket is `slot` columns wide; the last column of a wide slot is left empty as a gap
    let rows = (inner.height - 1) as u64; // last line is the date axis
    let slot = (inner.width as usize / view.buckets.len()).clamp(1, 6);
    let bar = if slot > 1 { slot - 1 } else { 1 };
    const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let mut lines: Vec<Line> = (0..rows)
        .map(|row| {
            let floor = (rows - 1 - row) * 8; // eighths of a cell below this row
            let text: String = view
                .buckets
                .iter()
                .map(|&(_, n)| {
                    // a day with any commit always shows at least a sliver
                    let level = if max == 0 { 0 } else { (n * rows * 8).div_ceil(max) };
                    let cell = EIGHTHS[level.saturating_sub(floor).min(8) as usize];
                    format!("{}{}", cell.repeat(bar), " ".repeat(slot - bar))
                })
                .collect();
            Line::from(text).fg(BAR)
        })
        .collect();

    let width = (slot * view.buckets.len()).min(inner.width as usize);
    let (first, last) = (short(view.buckets[0].0), short(view.buckets[view.buckets.len() - 1].0));
    lines.push(Line::from(format!("{first}{last:>pad$}", pad = width.saturating_sub(first.len()))).fg(DIM));
    f.render_widget(Paragraph::new(lines), inner);
}

/// Ranked rows: number, name, proportional bar, value.
fn ranked<'a>(rows: impl Iterator<Item = (String, u64, Vec<Span<'a>>)>, max: u64, width: usize, value_w: usize) -> Vec<Line<'a>> {
    let bar_w = (width / 4).clamp(4, 16);
    let name_w = width.saturating_sub(3 + bar_w + 2 + value_w).max(6);
    rows.enumerate()
        .map(|(i, (name, weight, value))| {
            let filled = if max == 0 { 0 } else { (weight * bar_w as u64).div_ceil(max) as usize };
            let mut spans = vec![
                format!("{:>2} ", i + 1).fg(DIM),
                fit(&name, name_w).into(),
                " ".into(),
                "█".repeat(filled).fg(BAR),
                "░".repeat(bar_w - filled).fg(DIM),
                " ".into(),
            ];
            spans.extend(value);
            Line::from(spans)
        })
        .collect()
}

fn empty<'a>() -> Vec<Line<'a>> {
    vec![Line::from("no commits in this period").fg(DIM)]
}

fn draw_keys(f: &mut Frame, area: Rect, data: &Data, view: &View) {
    let block = panel(if data.multi() { "Most active repos" } else { "Top contributors" });
    let width = block.inner(area).width as usize;
    let max = view.top_keys.first().map_or(0, |k| k.1);
    let rows = view.top_keys.iter().map(|(name, n)| (name.clone(), *n, vec![Span::from(format!("{n:>5}"))]));
    let lines = if view.top_keys.is_empty() { empty() } else { ranked(rows, max, width, 5) };
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_files(f: &mut Frame, area: Rect, view: &View) {
    let block = panel("Most changed files");
    let width = block.inner(area).width as usize;
    let max = view.top_files.first().map_or(0, |f| f.1 + f.2);
    let rows = view.top_files.iter().map(|(path, a, d)| {
        (path.clone(), a + d, vec![format!("{:>7}", format!("+{a}")).fg(BAR), format!("{:>7}", format!("−{d}")).fg(Color::Red)])
    });
    let lines = if view.top_files.is_empty() { empty() } else { ranked(rows, max, width, 14) };
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_heat(f: &mut Frame, area: Rect, view: &View) {
    let block = panel(&format!("Activity, last {} weeks", view.heat.len()));
    let inner_w = block.inner(area).width as usize;
    let max = view.heat.iter().flatten().copied().max().unwrap_or(0);
    // show as many of the most recent weeks as fit: 4 columns of labels, 2 per week
    let weeks = &view.heat[view.heat.len().saturating_sub(inner_w.saturating_sub(4) / 2)..];

    let mut lines: Vec<Line> = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .iter()
        .enumerate()
        .map(|(day, label)| {
            let mut spans = vec![format!("{label} ").fg(DIM)];
            spans.extend(weeks.iter().map(|week| match week[day] {
                0 => "· ".fg(DIM),
                // square-root scale: one very busy day should not turn every other day the palest green
                n => "■ ".fg(HEAT[(((n as f64 / max as f64).sqrt() * 4.0).ceil() as usize).clamp(1, 4) - 1]),
            }));
            Line::from(spans)
        })
        .collect();
    let mut legend = vec![Span::from("    less ").fg(DIM), "· ".fg(DIM)];
    legend.extend(HEAT.iter().map(|&c| "■ ".fg(c)));
    legend.push(format!("more   busiest day: {max}").fg(DIM));
    lines.push(Line::default());
    lines.push(Line::from(legend));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn render(data: &Data, days: u64, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, data, &data.view(days))).unwrap();
        crate::screen_text(term.backend().buffer())
    }

    #[test]
    fn single_repo_screen_shows_every_panel() {
        let s = render(&crate::data::tests::sample(&["app"]), 30, 110, 30);
        for want in ["git-stats", "app", "30 days", "2 commits", "+15", "−2", "Commits per day", "max 2", "Top contributors", "Alice", "Bob", "Most changed files", "src/main.rs", "Activity, last 26 weeks", "Mon", "Sun", "busiest day: 2", "q quit"] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        assert!(s.contains('█'), "chart should draw a full bar for the busiest day");
    }

    #[test]
    fn multi_repo_screen_ranks_repos() {
        let s = render(&crate::data::tests::sample(&["app", "site"]), 90, 110, 30);
        for want in ["2 repos in", "Commits per week", "Most active repos", "site/src/main.rs", "4 commits"] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
    }

    #[test]
    fn tiny_terminal_and_empty_history_do_not_panic() {
        let mut data = crate::data::tests::sample(&["app"]);
        render(&data, 365, 20, 6);
        render(&data, 7, 1, 1);
        data.commits.clear();
        assert!(render(&data, 30, 110, 30).contains("no commits in this period"));
    }

    #[test]
    fn fit_keeps_the_end_of_long_paths() {
        assert_eq!(fit("abc", 5), "abc  ");
        assert_eq!(fit("src/deep/folder/main.rs", 10), "…r/main.rs");
        assert_eq!(fit("ไทย/ไฟล์.rs", 6).chars().count(), 6);
    }
}
