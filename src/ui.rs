use crate::locale::{self, Language, lf, tr};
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
        ensure!(!inv.items.is_empty(), tr("No resources", "Nessuna risorsa"));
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
                    ("[-]", Color::Yellow, tr("Excluded", "Escluso"))
                } else if item.problem.is_some() {
                    ("[!]", Color::Yellow, tr("Blocked", "Bloccato"))
                } else if on {
                    ("[x]", Color::Green, tr("Selected", "Selezionato"))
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
            tr("Excluded", "Escluso")
        } else {
            item.problem.as_deref().unwrap_or(tr("Ready", "Pronto"))
        };
        let info = if self.notice.is_empty() {
            lf!(
                "{} selected · {} · {} · {reason}",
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
                tr(
                    "↑↓ Move  Space Select  A All  D Docker  X Exclude/enable",
                    "↑↓ Muovi  Spazio Seleziona  A Tutti  D Docker  X Escludi/riattiva",
                )
                .into(),
                tr(
                    "G Settings  P Dry-run  Enter Refresh & review  R Reload  Q Quit",
                    "G Impostazioni  P Dry-run  Invio Indici+riepilogo  R Rileggi  Q Esci",
                )
                .into(),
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
            ensure!(
                !item.excluded(&self.ex),
                tr(
                    "Enable the node or CT first",
                    "Riattivare prima il nodo o il CT"
                )
            );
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
            lf!("Excluded · {key}", "Escluso · {key}")
        } else {
            lf!(
                "Enabled · {key} · R to reload services",
                "Riattivato · {key} · R per rileggere i servizi"
            )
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
                let color = if s.contains("STOP") || s.contains("ERRORE") || s.contains("ERROR") {
                    Color::Red
                } else if s.contains("SALTATO")
                    || s.contains("SKIPPED")
                    || s.contains("Invariato")
                    || s.contains("Unchanged")
                {
                    Color::Yellow
                } else if s.contains("FINE") || s.contains("DONE") || s.contains("· OK") {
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
            lf!(
                "↑↓ Scroll · {}/{}   ",
                "↑↓ Scorri · {}/{}   ",
                *offset + 1,
                max + 1
            )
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
            &format!(
                "Job {id} · {}",
                if done {
                    tr("Result", "Esito")
                } else {
                    tr("Running", "Esecuzione")
                }
            ),
            &lines,
            tr(
                "Q Close view · job continues · moxsmith --status",
                "Q Chiudi vista · il job continua · moxsmith --status",
            ),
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
    lines.push(tr("Services may be interrupted. No automatic node reboots. Stop on first error.", "Possibile interruzione dei servizi. Nessun riavvio automatico dei nodi. Stop al primo errore.").into());
    let can_apply = !dry && total > 0;
    let heading = if dry {
        tr("Dry-run · local indexes", "Dry-run · indici locali")
    } else {
        tr("Review", "Riepilogo")
    };
    let mut off = 0;
    // Discard input buffered while preparing the plan, before confirmation.
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }
    loop {
        let prompt = if !can_apply {
            tr("Esc Back · Q Quit", "Esc Indietro · Q Esci")
        } else if demo {
            tr(
                "S Simulate · E Test failure · Esc Back",
                "S Simula · E Prova errore · Esc Indietro",
            )
        } else {
            tr(
                "S Confirm and run · Esc Back · Q Quit",
                "S Conferma ed esegui · Esc Indietro · Q Esci",
            )
        };
        display(
            t,
            demo,
            &lf!(
                "{heading} · {total} changes",
                "{heading} · {total} modifiche"
            ),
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
                                tr("OK · check passed", "OK · verifica superata")
                            } else if i == 0 {
                                tr("ERROR · health check", "ERRORE · healthcheck")
                            } else {
                                tr("SKIPPED", "SALTATO")
                            }
                        )
                    })
                    .collect();
                lines.push(
                    tr(
                        "Simulation complete. No changes made.",
                        "Simulazione conclusa. Nessuna modifica.",
                    )
                    .into(),
                );
                off = 0;
                loop {
                    display(
                        t,
                        true,
                        tr("Simulated result", "Esito simulato"),
                        &lines,
                        tr("Esc Back · Q Quit", "Esc Indietro · Q Esci"),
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

const LANGUAGES: [Language; 2] = [Language::English, Language::Italian];

fn render_settings(f: &mut Frame, demo: bool, focus: &mut ListState, notice: &str) {
    let (body, footer) = title(f, tr("Settings", "Impostazioni"), demo);
    let [label, choices, note] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Min(0),
    ])
    .areas(body);
    f.render_widget(Paragraph::new(tr("Language", "Lingua")).fg(BLUE), label);
    let rows = LANGUAGES
        .into_iter()
        .zip(["English", "Italiano"])
        .map(|(language, name)| {
            let active = locale::current() == language;
            let mark = if active { "[x]" } else { "[ ]" };
            ListItem::new(Line::from(vec![
                Span::styled(
                    mark,
                    Style::new().fg(if active { Color::Green } else { LOW }),
                ),
                Span::raw(format!(" {name}")),
            ]))
        })
        .collect::<Vec<_>>();
    f.render_stateful_widget(
        List::new(rows)
            .highlight_symbol("› ")
            .highlight_style(Style::new().reversed()),
        choices,
        focus,
    );
    f.render_widget(
        Paragraph::new(notice)
            .fg(Color::Yellow)
            .wrap(Wrap { trim: false }),
        note,
    );
    f.render_widget(
        Paragraph::new(tr(
            "↑↓ Choose  Enter Save  Esc Back",
            "↑↓ Scegli  Invio Salva  Esc Indietro",
        ))
        .fg(BLUE)
        .wrap(Wrap { trim: true }),
        footer,
    );
}

fn settings(t: &mut DefaultTerminal, demo: bool) -> Result<bool> {
    let initial = locale::current();
    let mut focus =
        ListState::default().with_selected(Some(usize::from(initial == Language::Italian)));
    let mut notice = String::new();
    loop {
        t.draw(|f| render_settings(f, demo, &mut focus, &notice))?;
        match read_key()? {
            KeyCode::Up | KeyCode::Char('k') => focus.select(Some(0)),
            KeyCode::Down | KeyCode::Char('j') => focus.select(Some(1)),
            KeyCode::Esc | KeyCode::Char('q') => return Ok(false),
            KeyCode::Enter => {
                let selected = LANGUAGES[focus.selected().unwrap_or_default()];
                // Demo mode must never touch host settings.
                if !demo && let Err(e) = locale::save(selected) {
                    notice = lf!("Unable to save: {e:#}", "Impossibile salvare: {e:#}");
                    continue;
                }
                locale::set(selected);
                return Ok(selected != initial);
            }
            _ => {}
        }
    }
}

fn run(t: &mut DefaultTerminal, demo: bool, notice: String) -> Result<()> {
    message(
        t,
        demo,
        tr("Inventory", "Inventario"),
        tr(
            "Discovering nodes, LXC and Compose services…",
            "Rilevamento nodi, LXC e servizi Compose…",
        ),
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
            KeyCode::Char('g' | 'G') | KeyCode::F(2) => {
                if settings(t, demo)? {
                    if !demo {
                        // Re-read human-readable discovery reasons in the new language.
                        // Keep only selections that remain eligible; never alter a confirmed plan.
                        let key = p.inv.items[i].key();
                        message(
                            t,
                            false,
                            tr("Inventory", "Inventario"),
                            tr("Refreshing…", "Aggiornamento…"),
                        )?;
                        match Picker::new(false) {
                            Ok(mut next) => {
                                next.selected = p
                                    .selected
                                    .iter()
                                    .filter(|k| {
                                        next.inv.items.iter().any(|r| {
                                            r.key() == **k
                                                && r.problem.is_none()
                                                && !r.excluded(&next.ex)
                                        })
                                    })
                                    .cloned()
                                    .collect();
                                next.focus.select(Some(
                                    next.inv
                                        .items
                                        .iter()
                                        .position(|r| r.key() == key)
                                        .unwrap_or_default(),
                                ));
                                p = next;
                            }
                            Err(e) => {
                                p.selected.clear();
                                p.notice = lf!(
                                    "Language saved; reload failed: {e:#}",
                                    "Lingua salvata; rilettura fallita: {e:#}"
                                );
                                continue;
                            }
                        }
                    }
                    p.notice = if demo {
                        tr(
                            "Language changed (demo only)",
                            "Lingua cambiata (solo demo)",
                        )
                    } else {
                        tr("Language saved", "Lingua salvata")
                    }
                    .into();
                }
            }
            KeyCode::Char('r' | 'R') => {
                if !demo {
                    message(
                        t,
                        false,
                        tr("Inventory", "Inventario"),
                        tr("Refreshing…", "Aggiornamento…"),
                    )?;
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
                    p.notice = tr(
                        "Select at least one resource",
                        "Seleziona almeno una risorsa",
                    )
                    .into();
                    continue;
                }
                let dry = k != KeyCode::Enter;
                let result = engine::plan(&p.inv, &p.selected, &p.ex, !dry, demo, |key| {
                    let _ = message(
                        t,
                        demo,
                        if dry {
                            "Dry-run"
                        } else {
                            tr("Preparing", "Preparazione")
                        },
                        &lf!("Checking {key}…", "Verifica di {key}…"),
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
                                tr("Plan blocked", "Piano bloccato"),
                                &[format!("{err:#}")],
                                tr("Esc Back · Q Quit", "Esc Indietro · Q Esci"),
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
        tr(
            "An interactive terminal is required. Use --dry-run for text output",
            "Serve un terminale interattivo. Per output testo usare --dry-run"
        )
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
        message(
            t,
            false,
            "Moxsmith",
            tr("Checking for updates…", "Controllo aggiornamenti…"),
        )?;
        match update::check() {
            Ok(Some(version)) => {
                let lines = [lf!("Installed version: {}", "Versione installata: {}", env!("CARGO_PKG_VERSION")), lf!("New version: {version}", "Nuova versione: {version}"), String::new(), tr("Download the official .deb, verify SHA-256 and start APT. No cluster updates.", "Scarica il pacchetto .deb ufficiale, verifica SHA-256 e avvia APT. Nessun aggiornamento del cluster.").into()];
                let mut off = 0;
                while event::poll(Duration::ZERO)? {
                    event::read()?;
                }
                loop {
                    display(
                        t,
                        false,
                        tr(
                            "Moxsmith update available",
                            "Aggiornamento Moxsmith disponibile",
                        ),
                        &lines,
                        tr(
                            "U Update Moxsmith · Enter/Esc Continue · Q Quit",
                            "U Aggiorna Moxsmith · Invio/Esc Continua · Q Esci",
                        ),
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
            Ok(None) => {
                notice = lf!(
                    "Moxsmith {} · up to date",
                    "Moxsmith {} · aggiornato",
                    env!("CARGO_PKG_VERSION")
                )
            }
            Err(_) => {
                notice = tr(
                    "Update check unavailable · you can continue",
                    "Controllo aggiornamenti non disponibile · puoi continuare",
                )
                .into()
            }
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
    fn settings_and_inventory_follow_language() {
        let mut picker = Picker::new(true).unwrap();
        picker.select(true);
        let selected = picker.selected.clone();
        let mut t = Terminal::new(TestBackend::new(96, 20)).unwrap();
        let mut focus = ListState::default().with_selected(Some(0));
        for (language, heading, label, active) in [
            (Language::English, "Settings", "Language", "[x] English"),
            (Language::Italian, "Impostazioni", "Lingua", "[x] Italiano"),
        ] {
            locale::set(language);
            t.draw(|f| render_settings(f, true, &mut focus, ""))
                .unwrap();
            let buf = t.backend().buffer();
            let text = buf.content.iter().map(|c| c.symbol()).collect::<String>();
            assert!(
                text.contains(heading) && text.contains(label) && text.contains(active),
                "{text}"
            );
            t.draw(|f| picker.render(f)).unwrap();
            let text = t
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains(heading));
            assert_eq!(picker.selected, selected);
        }
        locale::set(Language::English);
    }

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
