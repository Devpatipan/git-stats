mod data;
mod ui;

use std::{path::PathBuf, process::ExitCode};

use ratatui::{
    Terminal,
    backend::TestBackend,
    buffer::Buffer,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
};

const PERIODS: [u64; 4] = [7, 30, 90, data::MAX_DAYS];

const HELP: &str = "\
git-stats: commit activity of a repository, or of every repository in a folder

Usage: git-stats [PATH] [--days N] [--print]

  PATH       a git repository, or a folder whose direct children are repositories
             (default: current folder)
  --days N   period to show: 7, 30, 90 or 365 (default: 30)
  --print    print one screen as plain text and exit (for piping or saving)

Keys:  q quit   left/right change period   r reload";

struct Args {
    path: PathBuf,
    period: usize, // index into PERIODS
    print: bool,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut out = Args { path: PathBuf::from("."), period: 1, print: false };
    let mut args = args.skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--print" => out.print = true,
            "--days" => {
                let value = args.next().ok_or("--days needs a number")?;
                out.period = PERIODS
                    .iter()
                    .position(|p| p.to_string() == value)
                    .ok_or(format!("--days must be one of 7, 30, 90, 365 (got {value})"))?;
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
            path => out.path = PathBuf::from(path),
        }
    }
    Ok(Some(out))
}

/// The screen as plain text, one line per row, without colours.
fn screen_text(buf: &Buffer) -> String {
    buf.content()
        .chunks(buf.area.width.max(1) as usize)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>().trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn run(args: Args) -> Result<(), String> {
    let mut data = data::load(&args.path)?;
    let mut period = args.period;

    if args.print {
        let mut term = Terminal::new(TestBackend::new(110, 30)).map_err(|e| e.to_string())?;
        term.draw(|f| ui::draw(f, &data, &data.view(PERIODS[period]))).map_err(|e| e.to_string())?;
        println!("{}", screen_text(term.backend().buffer()));
        return Ok(());
    }

    let mut term = ratatui::init();
    let result = (|| -> std::io::Result<Result<(), String>> {
        loop {
            let view = data.view(PERIODS[period]);
            term.draw(|f| ui::draw(f, &data, &view))?;
            let Event::Key(key) = event::read()? else { continue }; // a resize just redraws
            if key.kind != KeyEventKind::Press {
                continue; // Windows also reports key release
            }
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => return Ok(Ok(())),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return Ok(Ok(())),
                KeyCode::Left => period = period.saturating_sub(1),
                KeyCode::Right => period = (period + 1).min(PERIODS.len() - 1),
                KeyCode::Char('r') => match data::load(&args.path) {
                    Ok(fresh) => data = fresh,
                    Err(e) => return Ok(Err(e)),
                },
                _ => {}
            }
        }
    })();
    ratatui::restore(); // always give the terminal back, even after an error
    result.map_err(|e| e.to_string())?
}

fn main() -> ExitCode {
    match parse_args(std::env::args()) {
        Ok(None) => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(Some(args)) => match run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("git-stats: {e}");
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            eprintln!("git-stats: {e}\n\n{HELP}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Args>, String> {
        parse_args(std::iter::once("git-stats").chain(args.iter().copied()).map(String::from))
    }

    #[test]
    fn args_defaults_and_options() {
        let a = parse(&[]).unwrap().unwrap();
        assert_eq!((a.path, PERIODS[a.period], a.print), (PathBuf::from("."), 30, false));
        let a = parse(&["C:/dev", "--days", "90", "--print"]).unwrap().unwrap();
        assert_eq!((a.path, PERIODS[a.period], a.print), (PathBuf::from("C:/dev"), 90, true));
        assert!(parse(&["--help"]).unwrap().is_none());
        assert!(parse(&["--days", "12"]).is_err());
        assert!(parse(&["--days"]).is_err());
        assert!(parse(&["--wat"]).is_err());
    }
}
