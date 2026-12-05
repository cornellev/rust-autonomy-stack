//! Switchable terminal view of node logs and status.
//!
//! Entered only when stdout is a terminal. A pipe keeps the prefixed lines.

use std::time::Duration;

use anyhow::{Context, Result};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

use crate::logs::LogHub;
use crate::status::NodeStatus;

/// Cornell red, the same `#B31B1B` as [`crate::ui`].
const CORNELL_RED: Color = Color::Rgb(0xB3, 0x1B, 0x1B);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    All,
    Node(usize),
    Status,
}

impl View {
    fn label<'a>(&'a self, nodes: &'a [String]) -> &'a str {
        match self {
            View::All => "all",
            View::Status => "status",
            View::Node(index) => nodes.get(*index).map(String::as_str).unwrap_or("node"),
        }
    }
}

struct Model {
    car: String,
    nodes: Vec<String>,
    view: View,
}

impl Model {
    fn new(car: &str, nodes: &[String]) -> Self {
        Self {
            car: car.to_string(),
            nodes: nodes.to_vec(),
            view: View::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Stay,
    Interrupt,
}

pub(crate) struct Console {
    terminal: Terminal<CrosstermBackend<std::io::Stdout>>,
    model: Model,
}

impl Console {
    pub(crate) fn enter(car: &str, nodes: &[String]) -> Result<Self> {
        enable_raw_mode().context("enabling raw mode")?;
        if let Err(err) = execute!(std::io::stdout(), EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err).context("entering alternate screen");
        }
        let backend = CrosstermBackend::new(std::io::stdout());
        let terminal = match Terminal::new(backend) {
            Ok(terminal) => terminal,
            Err(err) => {
                let _ = disable_raw_mode();
                let _ = execute!(std::io::stdout(), LeaveAlternateScreen);
                return Err(err).context("creating terminal");
            }
        };
        Ok(Self {
            terminal,
            model: Model::new(car, nodes),
        })
    }

    pub(crate) fn show_status(&mut self) {
        self.model.view = View::Status;
    }

    pub(crate) fn poll(&mut self, timeout: Duration) -> Result<Action> {
        if !event::poll(timeout).context("polling terminal")? {
            return Ok(Action::Stay);
        }
        match event::read().context("reading terminal")? {
            Event::Key(key) => Ok(on_key(&mut self.model, key)),
            _ => Ok(Action::Stay),
        }
    }

    pub(crate) fn draw(&mut self, hub: &LogHub, rows: &[NodeStatus]) -> Result<()> {
        let running = rows.iter().filter(|row| row.state.is_running()).count();
        let failed = rows.iter().filter(|row| row.state.is_failed()).count();
        let view = self.model.view.label(&self.model.nodes).to_string();
        let header = format!(
            " {}  {view}  {running} running  {failed} failed  {} dropped   a all  1-9 node  s status  q quit ",
            self.model.car.to_uppercase(),
            hub.drops(),
        );
        let body: Vec<String> = match self.model.view {
            View::All => hub
                .merged()
                .into_iter()
                .map(|line| format!("[{}] {}", line.node, line.text))
                .collect(),
            View::Node(index) => {
                let name = self
                    .model
                    .nodes
                    .get(index)
                    .map(String::as_str)
                    .unwrap_or("");
                hub.node_lines(name)
            }
            View::Status => crate::status::render_table(rows)
                .lines()
                .map(str::to_string)
                .collect(),
        };
        self.terminal
            .draw(|frame| {
                let area = frame.area();
                let chunks =
                    Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(area);
                let style = Style::default()
                    .fg(Color::White)
                    .bg(CORNELL_RED)
                    .add_modifier(Modifier::BOLD);
                frame.render_widget(Paragraph::new(header).style(style), chunks[0]);
                let height = chunks[1].height as usize;
                let start = body.len().saturating_sub(height);
                let shown: Vec<Line> = body[start..]
                    .iter()
                    .map(|line| Line::from(line.as_str()))
                    .collect();
                frame.render_widget(Paragraph::new(shown), chunks[1]);
            })
            .context("drawing console")?;
        Ok(())
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

fn on_key(model: &mut Model, key: KeyEvent) -> Action {
    if key.kind == KeyEventKind::Release {
        return Action::Stay;
    }
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Action::Interrupt,
        KeyCode::Char('\u{3}') => Action::Interrupt,
        KeyCode::Char('q' | 'Q') => Action::Interrupt,
        KeyCode::Char('a' | 'A') => {
            model.view = View::All;
            Action::Stay
        }
        KeyCode::Char('s' | 'S') => {
            model.view = View::Status;
            Action::Stay
        }
        // shortcut: cars with more than 9 nodes have no key, upgrade if a manifest grows past that
        KeyCode::Char(digit @ '1'..='9') => {
            let index = (digit as u8 - b'1') as usize;
            if index < model.nodes.len() {
                model.view = View::Node(index);
            }
            Action::Stay
        }
        _ => Action::Stay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(model: &mut Model, ch: char) -> Action {
        on_key(model, KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
    }

    #[test]
    fn keys_switch_the_view_and_ctrl_c_interrupts() {
        let mut model = Model::new("sim", &["perception".into(), "planning".into()]);
        assert_eq!(model.view, View::All);

        assert_eq!(press(&mut model, '1'), Action::Stay);
        assert_eq!(model.view, View::Node(0));

        assert_eq!(press(&mut model, 'a'), Action::Stay);
        assert_eq!(model.view, View::All);

        assert_eq!(press(&mut model, 's'), Action::Stay);
        assert_eq!(model.view, View::Status);

        assert_eq!(
            on_key(
                &mut model,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
            ),
            Action::Interrupt
        );
        assert_eq!(model.view, View::Status);
        assert_eq!(
            on_key(
                &mut model,
                KeyEvent::new(KeyCode::Char('\u{3}'), KeyModifiers::NONE)
            ),
            Action::Interrupt
        );

        assert_eq!(press(&mut model, 'q'), Action::Interrupt);
        assert_eq!(press(&mut model, '9'), Action::Stay);
        assert_eq!(model.view, View::Status);

        let mut release = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        assert_eq!(on_key(&mut model, release), Action::Stay);
        assert_eq!(model.view, View::Status);
    }
}
