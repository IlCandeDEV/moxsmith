use crate::{
    engine::{self, Selection, Step},
    inventory::{self, Inventory, Kind},
    jobs,
    storage::{self, Exclusions},
    update,
};
use anyhow::{Result, ensure};
use crossterm::event::{self, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{List, ListItem, ListState, Paragraph, Wrap},
};
use std::{io::IsTerminal, time::Duration};

const BLUE: Color = Color::Cyan;
const LOW: Color = Color::DarkGray;
fn title(f: &mut Frame, label: &str, demo: bool) -> (ratatui::layout::Rect, ratatui::layout::Rect) {
    let [header, sub, content, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Min(2),
        Constraint::Length(3),
    ])
    .margin(1)
    .areas(f.area());
    let tag = if demo { " DEMO " } else { " PVE 9 " };
    f.render_widget(
        Line::from(vec![
            " MOXSMITH ".black().on_cyan().bold(),
            "  ".into(),
            tag.black().on_yellow().bold(),
        ]),
        header,
    );
    f.render_widget(Paragraph::new(label).fg(BLUE), sub);
    (content, foot)
}

fn message(t: &mut DefaultTerminal, demo: bool, heading: &str, detail: &str) -> Result<()> {
    t.draw(|f| {
        let (body, _) = title(f, heading, demo);
        f.render_widget(Paragraph::new(detail).wrap(Wrap { trim: false }), body);
    })?;
    Ok(())
}

fn read_key() -> Result<KeyCode> {
    loop {
        if let event::Event::Key(k) = event::read()? {
            if k.kind == KeyEventKind::Release {
                continue;
            }
            if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
                return Ok(KeyCode::Char('q'));
            }
            if k.kind == KeyEventKind::Repeat && !matches!(k.code, KeyCode::Up | KeyCode::Down) {
                continue;
            }
            return Ok(k.code);
        } else {
            return Ok(KeyCode::Null);
        }
    }
}

struct Picker {
    inv: Inventory,
    ex: Exclusions,
    selected: Selection,
    focus: ListState,
    demo: bool,
    notice: String,
}

impl Picker {
    fn new(demo: bool) -> Result<Self> {
        let ex = if demo {
            Exclusions::from(["ct/502".into()])
        } else {
            storage::load()?
        };
        let inv = if demo {
            engine::demo()
        } else {
            inventory::discover(&ex)?
        };
        ensure!(!inv.items.is_empty(), "Nessuna risorsa");
        Ok(Self {
            inv,
            ex,
            selected: Selection::new(),
            focus: ListState::default().with_selected(Some(0)),
            demo,
            notice: String::new(),
        })
    }
    fn render(&mut self, f: &mut Frame) {
        let (area, footer) = title(f, &self.inv.status, self.demo);
        let width = area.width as usize;
        let compact = width < 59;
        let rows: Vec<ListItem> = self
            .inv
            .items
            .iter()
            .map(|item| {
                let host = matches!(item.kind, Kind::Host);
                let key = item.key();
                let excluded = item.excluded(&self.ex);
                let on = self.selected.contains(&key);
                let (mark, color, state) = if excluded {
                    ("[-]", Color::Yellow, "Escluso")
                } else if item.problem.is_some() {
                    ("[!]", Color::Yellow, "Bloccato")
                } else if on {
                    ("[x]", Color::Green, "Selezionato")
                } else {
                    ("[ ]", LOW, "")
                };
                let indent = match item.kind {
                    Kind::Host => "",
                    Kind::Guest(_) => "  ",
                    Kind::Compose(..) => "    ",
                };
                let used = if compact { 7 } else { 31 };
                let n = width.saturating_sub(used);
                let name = format!("{indent}{}", item.name);
                let style = if host {
                    Style::new().bold()
                } else {
                    Style::new()
                };
                let mut line = vec![
                    Span::styled(mark, Style::new().fg(color)),
                    Span::styled(format!(" {name:<n$.n$} "), style),
                ];
                if !compact {
                    line.push(Span::styled(
                        format!("{:<11.11}", item.label()),
                        Style::new().fg(BLUE),
                    ));
                    line.push(Span::styled(state, Style::new().fg(color)));
                }
                ListItem::new(Line::from(line))
            })
            .collect();
        let list = List::new(rows)
            .highlight_symbol("› ")
            .highlight_style(Style::new().reversed());
        f.render_stateful_widget(list, area, &mut self.focus);
        let i = self.focus.selected().unwrap_or_default();
        let item = &self.inv.items[i];
        let reason = if item.excluded(&self.ex) {
            "Escluso"
        } else {
            item.problem.as_deref().unwrap_or("Pronto")
        };
        let info = if self.notice.is_empty() {
            format!(
                "{} scelte · {} · {} · {reason}",
                self.selected.len(),
                item.key(),
                item.label()
            )
        } else {
            self.notice.clone()
        };
        f.render_widget(
            Paragraph::new(vec![
                Line::from(info).fg(Color::Yellow),
                "↑↓ Muovi  Spazio Seleziona  A Tutti  D Docker  X Escludi/riattiva".into(),
                "P Dry-run  Invio Aggiorna indici e prepara  R Rileggi  Q Esci".into(),
            ]),
            footer,
        )
    }
    fn select(&mut self, docker: bool) {
        let all: Selection = self
            .inv
            .items
            .iter()
            .filter(|i| {
                i.problem.is_none()
                    && !i.excluded(&self.ex)
                    && (!docker || matches!(i.kind, Kind::Compose(..)))
            })
            .map(|i| i.key())
            .collect();
        if self.selected == all {
            self.selected.clear()
        } else {
            self.selected = all
        }
    }
    fn exclude(&mut self, i: usize) -> Result<()> {
        let item = &self.inv.items[i];
        let key = item.key();
        let mut next = self.ex.clone();
        if !next.remove(&key) {
            ensure!(!item.excluded(&self.ex), "Riattivare prima il nodo o il CT");
            next.insert(key.clone());
        }
        if !self.demo {
            storage::save(&self.ex, &next)?;
        }
        self.ex = next;
        self.selected.retain(|k| {
            self.inv
                .items
                .iter()
                .any(|r| k == &r.key() && !r.excluded(&self.ex))
        });
        self.notice = if self.ex.contains(&key) {
            format!("Escluso · {key}")
        } else {
            format!("Riattivato · {key} · R per rileggere i servizi")
        };
        Ok(())
    }
}

fn display(
    t: &mut DefaultTerminal,
    demo: bool,
    heading: &str,
    lines: &[String],
    footer: &str,
    offset: &mut u16,
) -> Result<()> {
    t.draw(|f| {
        let (body, foot) = title(f, heading, demo);
        let lines: Vec<Line> = lines
            .iter()
            .map(|s| {
                let color = if s.contains("STOP") || s.contains("ERRORE") {
                    Color::Red
                } else if s.contains("SALTATO") || s.contains("Invariato") {
                    Color::Yellow
                } else if s.contains("FINE") || s.contains("· OK") {
                    Color::Green
                } else {
                    Color::Reset
                };
                Line::from(s.as_str()).fg(color)
            })
            .collect();
        let p = Paragraph::new(lines).wrap(Wrap { trim: false });
        let max = p
            .line_count(body.width)
            .saturating_sub(body.height.into())
            .min(u16::MAX as usize) as u16;
        *offset = (*offset).min(max);
        f.render_widget(p.scroll((*offset, 0)), body);
        let hint = if max > 0 {
            format!("↑↓ Scorri · {}/{}   ", *offset + 1, max + 1)
        } else {
            String::new()
        };
        f.render_widget(
            Paragraph::new(format!("{hint}{footer}"))
                .fg(BLUE)
                .wrap(Wrap { trim: true }),
            foot,
        );
    })?;
    Ok(())
}

fn scroll(k: KeyCode, off: &mut u16) {
    *off = match k {
        KeyCode::Up => off.saturating_sub(1),
        KeyCode::Down => off.saturating_add(1),
        KeyCode::PageUp => off.saturating_sub(8),
        KeyCode::PageDown => off.saturating_add(8),
        KeyCode::Home => 0,
        KeyCode::End => u16::MAX,
        _ => *off,
    }
}

fn follow(t: &mut DefaultTerminal, id: u64) -> Result<()> {
    let mut off = u16::MAX;
    let mut tail = true;
    loop {
        let log = jobs::status(id)?;
        let done = jobs::finished(&log);
        let lines = log.lines().map(String::from).collect::<Vec<_>>();
        if tail {
            off = u16::MAX
        }
        display(
            t,
            false,
            &format!("Job {id} · {}", if done { "Esito" } else { "Esecuzione" }),
            &lines,
            "Q Chiudi vista · il job continua · moxsmith --status",
            &mut off,
        )?;
        if event::poll(Duration::from_millis(800))? {
            let k = read_key()?;
            if matches!(k, KeyCode::Esc | KeyCode::Char('q')) {
                return Ok(());
            }
            tail = k == KeyCode::End;
            scroll(k, &mut off)
        }
    }
}

fn review(t: &mut DefaultTerminal, demo: bool, steps: &[Step], dry: bool) -> Result<bool> {
    let total = steps.iter().filter(|s| s.changed).count();
    let mut lines: Vec<_> = steps.iter().map(Step::line).collect();
    lines.push(String::new());
    lines.push("Possibile interruzione dei servizi. Nessun riavvio automatico dei nodi. Stop al primo errore.".into());
    let can_apply = !dry && total > 0;
    let heading = if dry {
        "Dry-run · indici locali"
    } else {
        "Riepilogo"
    };
    let mut off = 0;
    // Discard input buffered while preparing the plan, before confirmation.
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }
    loop {
        let prompt = if !can_apply {
            "Esc Indietro · Q Esci"
        } else if demo {
            "S Simula · E Prova errore · Esc Indietro"
        } else {
            "S Conferma ed esegui · Esc Indietro · Q Esci"
        };
        display(
            t,
            demo,
            &format!("{heading} · {total} modifiche"),
            &lines,
            prompt,
            &mut off,
        )?;
        let k = read_key()?;
        match k {
            KeyCode::Esc => return Ok(false),
            KeyCode::Char('q') => return Ok(true),
            KeyCode::Char('s' | 'S') if can_apply && !demo => {
                follow(t, jobs::launch(steps)?)?;
                return Ok(true);
            }
            KeyCode::Char('s' | 'S' | 'e' | 'E') if can_apply && demo => {
                let fail = matches!(k, KeyCode::Char('e' | 'E'));
                lines = steps
                    .iter()
                    .filter(|s| s.changed)
                    .enumerate()
                    .map(|(i, s)| {
                        format!(
                            "{} · {}",
                            s.key,
                            if !fail {
                                "OK · verifica superata"
                            } else if i == 0 {
                                "ERRORE · healthcheck"
                            } else {
                                "SALTATO"
                            }
                        )
                    })
                    .collect();
                lines.push("Simulazione conclusa. Nessuna modifica.".into());
                off = 0;
                loop {
                    display(
                        t,
                        true,
                        "Esito simulato",
                        &lines,
                        "Esc Indietro · Q Esci",
                        &mut off,
                    )?;
                    match read_key()? {
                        KeyCode::Esc => return Ok(false),
                        KeyCode::Char('q') => return Ok(true),
                        k => scroll(k, &mut off),
                    }
                }
            }
            _ => scroll(k, &mut off),
        }
    }
}

fn run(t: &mut DefaultTerminal, demo: bool, notice: String) -> Result<()> {
    message(
        t,
        demo,
        "Inventario",
        "Rilevamento nodi, LXC e servizi Compose…",
    )?;
    let mut p = Picker::new(demo)?;
    p.notice = notice;
    loop {
        t.draw(|f| p.render(f))?;
        let i = p.focus.selected().unwrap();
        let item = &p.inv.items[i];
        let k = read_key()?;
        p.notice.clear();
        match k {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
            KeyCode::Up | KeyCode::Char('k') => p.focus.select(Some(i.saturating_sub(1))),
            KeyCode::Down | KeyCode::Char('j') => {
                p.focus.select(Some((i + 1).min(p.inv.items.len() - 1)))
            }
            KeyCode::Char('a' | 'A') => p.select(false),
            KeyCode::Char('d' | 'D') => p.select(true),
            KeyCode::Char('x' | 'X') => {
                if let Err(e) = p.exclude(i) {
                    p.notice = format!("{e:#}")
                }
            }
            KeyCode::Char('r' | 'R') => {
                if !demo {
                    message(t, false, "Inventario", "Aggiornamento…")?;
                    p = Picker::new(false)?;
                }
            }
            KeyCode::Char(' ') if item.problem.is_none() && !item.excluded(&p.ex) => {
                let key = item.key();
                if !p.selected.remove(&key) {
                    p.selected.insert(key);
                }
            }
            KeyCode::Enter | KeyCode::Char('p' | 'P') => {
                if p.selected.is_empty() {
                    p.notice = "Seleziona almeno una risorsa".into();
                    continue;
                }
                let dry = k != KeyCode::Enter;
                let result = engine::plan(&p.inv, &p.selected, &p.ex, !dry, demo, |key| {
                    let _ = message(
                        t,
                        demo,
                        if dry { "Dry-run" } else { "Preparazione" },
                        &format!("Verifica di {key}…"),
                    );
                });
                match result {
                    Ok(steps) => {
                        if review(t, demo, &steps, dry)? {
                            return Ok(());
                        }
                    }
                    Err(err) => {
                        let mut off = 0;
                        loop {
                            display(
                                t,
                                demo,
                                "Piano bloccato",
                                &[format!("{err:#}")],
                                "Esc Indietro · Q Esci",
                                &mut off,
                            )?;
                            match read_key()? {
                                KeyCode::Esc => break,
                                KeyCode::Char('q') => return Ok(()),
                                k => scroll(k, &mut off),
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
pub fn start(demo: bool) -> Result<()> {
    ensure!(
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
        "Serve un terminale interattivo. Per output testo usare --dry-run"
    );
    let mut terminal = ratatui::init();
    let result = startup(&mut terminal, demo);
    ratatui::restore();
    match result? {
        Some(version) => update::install(version),
        None => Ok(()),
    }
}

fn startup(t: &mut DefaultTerminal, demo: bool) -> Result<Option<update::Version>> {
    let mut notice = String::new();
    if !demo {
        message(t, false, "Moxsmith", "Controllo aggiornamenti…")?;
        match update::check() {
            Ok(Some(version)) => {
                let lines = [format!("Versione installata: {}", env!("CARGO_PKG_VERSION")), format!("Nuova versione: {version}"), String::new(), "Scarica il pacchetto .deb ufficiale, verifica SHA-256 e avvia APT. Nessun aggiornamento del cluster.".into()];
                let mut off = 0;
                while event::poll(Duration::ZERO)? {
                    event::read()?;
                }
                loop {
                    display(
                        t,
                        false,
                        "Aggiornamento Moxsmith disponibile",
                        &lines,
                        "U Aggiorna Moxsmith · Invio/Esc Continua · Q Esci",
                        &mut off,
                    )?;
                    match read_key()? {
                        KeyCode::Char('u' | 'U') => return Ok(Some(version)),
                        KeyCode::Enter | KeyCode::Esc => break,
                        KeyCode::Char('q') => return Ok(None),
                        k => scroll(k, &mut off),
                    }
                }
            }
            Ok(None) => notice = format!("Moxsmith {} · aggiornato", env!("CARGO_PKG_VERSION")),
            Err(_) => notice = "Controllo aggiornamenti non disponibile · puoi continuare".into(),
        }
    }
    run(t, demo, notice)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    #[test]
    fn selection_and_rendering() {
        let mut p = Picker::new(true).unwrap();
        p.select(true);
        assert_eq!(p.selected.len(), 3);
        p.exclude(1).unwrap();
        assert_eq!(p.selected.len(), 1);
        p.select(false);
        assert!(!p.selected.contains("ct/502"));
        for (w, h) in [(80, 24), (42, 12), (120, 30)] {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| p.render(f)).unwrap();
            let b = t.backend().buffer();
            let text = b.content.iter().map(|c| c.symbol()).collect::<String>();
            assert!(text.contains("MOXSMITH") && text.contains("DEMO"));
        }
    }
}
