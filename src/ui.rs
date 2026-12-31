use crate::locale::{self, Language, lf, tr};
use crate::{
    engine::{self, Selection, Step},
    inventory::{self, Inventory, Item, Kind},
    jobs,
    storage::{self, Exclusions},
    tree, update,
};
use anyhow::{Result, ensure};
use crossterm::event::{self, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{List, ListItem, ListState, Paragraph, Wrap},
};
use std::{collections::BTreeSet, io::IsTerminal, sync::mpsc, thread, time::Duration};

const BLUE: Color = Color::LightCyan;
const LOW: Color = Color::DarkGray;
// Keycaps have semantic colors; the label is always visible without color.
type Hint = (&'static str, &'static str, Color);
const ACTION: Color = Color::LightGreen;
const CAUTION: Color = Color::LightYellow;
const EXIT: Color = Color::LightRed;
const SETTINGS: Color = Color::LightMagenta;

fn hint_lines(hints: &[Hint], width: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut line = Line::default();
    for &(key, label, color) in hints {
        let cap = Span::styled(
            format!("[{key}]"),
            Style::new().fg(Color::Black).bg(color).bold(),
        );
        let text = Span::raw(format!(" {label}")).bold();
        let size = cap.width() + text.width();
        if !line.spans.is_empty() && line.width() + 2 + size > usize::from(width) {
            lines.push(line);
            line = Line::default();
        }
        if !line.spans.is_empty() {
            line.spans.push(Span::raw("  "));
        }
        line.spans.extend([cap, text]);
    }
    if !line.spans.is_empty() {
        lines.push(line);
    }
    lines
}

fn ellipsize(text: &str, max_width: usize) -> String {
    if Span::raw(text).width() <= max_width {
        return text.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = Span::raw(ch.to_string()).width();
        if used + w >= max_width {
            break;
        }
        result.push(ch);
        used += w;
    }
    result.push('…');
    result
}

fn back_hints() -> [Hint; 2] {
    [
        ("Esc", tr("Back", "Indietro"), BLUE),
        ("Q", tr("Quit", "Esci"), EXIT),
    ]
}

fn title(f: &mut Frame, label: &str, demo: bool, footer_lines: usize) -> (Rect, Rect) {
    title_with_action(f, label, demo, footer_lines, None)
}

fn primary_key(key: &str, label: &str) -> Span<'static> {
    Span::styled(
        format!(" [{key}] {label} "),
        Style::new().fg(Color::Black).bg(ACTION).bold(),
    )
}

fn update_action(selected: usize, hidden: usize) -> Line<'static> {
    let mut note = lf!("{selected} selected", "{selected} selezionate");
    if hidden > 0 {
        note.push_str(&lf!(" · {hidden} hidden", " · {hidden} nascoste"));
    }
    note.push_str(if selected == 0 {
        tr(" · choose resources first", " · seleziona prima le risorse")
    } else {
        tr(" · review first", " · riepilogo prima")
    });
    Line::from(vec![
        primary_key("U", tr("Update", "Aggiorna")),
        Span::raw(format!("  {note}")),
    ])
}

fn title_with_action(
    f: &mut Frame,
    label: &str,
    demo: bool,
    footer_lines: usize,
    action: Option<Line<'_>>,
) -> (Rect, Rect) {
    // Preserve at least one resource row on short console windows.
    let footer_height =
        (footer_lines.min(u16::MAX as usize) as u16).min(f.area().height.saturating_sub(6));
    let [header, sub, content, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(footer_height),
    ])
    .margin(1)
    .areas(f.area());
    let tag = if demo { " DEMO " } else { " PVE 9 " };
    f.render_widget(
        Line::from(vec![
            " MOXSMITH ".black().bg(BLUE).bold(),
            format!(" v{}  ", env!("CARGO_PKG_VERSION")).fg(LOW),
            tag.black().bg(CAUTION).bold(),
        ]),
        header,
    );
    let mut heading = vec![Line::from(label).fg(BLUE).bold()];
    if let Some(action) = action {
        heading.push(action);
    }
    f.render_widget(Paragraph::new(heading), sub);
    (content, foot)
}

#[derive(Clone, Debug)]
struct Activity {
    detail: String,
    counts: Option<(usize, usize)>,
}

impl Activity {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            counts: None,
        }
    }

    fn counted(detail: impl Into<String>, completed: usize, total: usize) -> Self {
        Self {
            detail: detail.into(),
            counts: Some((completed, total)),
        }
    }
}

// A known total yields a real completion fraction. Otherwise the cyan
// segment moves along the track: it does not pretend to be a percentage.
fn meter(area: Rect, counts: Option<(usize, usize)>, tick: usize, color: Color) -> Line<'static> {
    let width = usize::from(area.width.min(64));
    let (begin, filled) = match counts {
        Some((completed, total)) if total > 0 => (
            0,
            (completed.min(total) as u128 * width as u128 / total as u128) as usize,
        ),
        Some(_) => (0, 0),
        None => {
            let filled = width.min(8);
            let span = width - filled;
            let position = tick % (span.saturating_mul(2).max(1));
            (
                position.min(span.saturating_mul(2).saturating_sub(position)),
                filled,
            )
        }
    };
    Line::from(vec![
        "░".repeat(begin).fg(LOW),
        "█".repeat(filled).fg(color),
        "░".repeat(width - begin - filled).fg(LOW),
    ])
}

fn count_label(completed: usize, total: usize) -> String {
    let percentage = if total == 0 {
        0
    } else {
        completed.min(total) as u128 * 100 / total as u128
    };
    format!("{completed}/{total} · {percentage}%")
}

fn render_activity(f: &mut Frame, demo: bool, heading: &str, activity: &Activity, tick: usize) {
    let (body, _) = title(f, heading, demo, 0);
    let status = activity.counts.map_or_else(
        || tr("Working…", "In corso…").to_owned(),
        |(completed, total)| lf!("{} checked", "{} verificate", count_label(completed, total)),
    );
    let spinner = ["◐", "◓", "◑", "◒"][tick % 4];
    let lines = vec![
        Line::from(vec![
            Span::styled(format!("{spinner} "), Style::new().fg(BLUE)),
            Span::raw(activity.detail.as_str()).bold(),
        ]),
        Line::default(),
        meter(body, activity.counts, tick, BLUE),
        Line::from(status).fg(BLUE),
    ];
    f.render_widget(Paragraph::new(lines), body);
}

// Only the main thread touches the terminal. The worker performs the same
// checks as before and is joined before review/confirmation can be shown.
fn busy<T: Send>(
    t: &mut DefaultTerminal,
    demo: bool,
    heading: &str,
    initial: Activity,
    work: impl FnOnce(mpsc::Sender<Activity>) -> Result<T> + Send,
) -> Result<T> {
    let mut activity = initial;
    let language = locale::current();
    t.draw(|f| render_activity(f, demo, heading, &activity, 0))?;
    thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        let worker = scope.spawn(move || {
            locale::set(language);
            work(send)
        });
        let mut tick = 0usize;
        loop {
            match receive.recv_timeout(Duration::from_millis(100)) {
                Ok(next) => activity = next,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            tick = tick.wrapping_add(1);
            t.draw(|f| render_activity(f, demo, heading, &activity, tick))?;
            // Ignore buffered input during checks; it must not trigger later actions.
            while event::poll(Duration::ZERO)? {
                event::read()?;
            }
        }
        let result = worker.join().map_err(|_| {
            anyhow::anyhow!(tr(
                "Background check failed",
                "Verifica in background fallita"
            ))
        })?;
        while event::poll(Duration::ZERO)? {
            event::read()?;
        }
        result
    })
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
            return Ok(match k.code {
                KeyCode::Char(c) if c.is_ascii_uppercase() => KeyCode::Char(c.to_ascii_lowercase()),
                code => code,
            });
        } else {
            return Ok(KeyCode::Null);
        }
    }
}

struct ResourceStatus {
    mark: &'static str,
    label: &'static str,
    color: Color,
    reason: Option<String>,
}

fn resource_status(item: &Item, ex: &Exclusions, selected: &Selection) -> ResourceStatus {
    let key = item.key();
    if item.excluded(ex) {
        let reason = if ex.contains(&key) {
            tr(
                "Saved rule for this resource",
                "Regola salvata per questa risorsa",
            )
            .into()
        } else if ex.contains(&format!("node/{}", item.node)) {
            lf!(
                "Parent node {} is excluded",
                "Il nodo padre {} è escluso",
                item.node
            )
        } else if let Some(ct) = item.ct {
            lf!("Parent LXC {ct} is excluded", "LXC padre {ct} è escluso")
        } else {
            tr("Excluded by a saved rule", "Escluso da una regola salvata").into()
        };
        ResourceStatus {
            mark: "[-]",
            label: tr("Excluded", "Escluso"),
            color: CAUTION,
            reason: Some(reason),
        }
    } else if let Some(reason) = &item.problem {
        ResourceStatus {
            mark: "[!]",
            label: tr("Blocked", "Bloccato"),
            color: EXIT,
            reason: Some(crate::system::clean(reason)),
        }
    } else if selected.contains(&key) {
        ResourceStatus {
            mark: "[x]",
            label: tr("Selected", "Selezionato"),
            color: ACTION,
            reason: None,
        }
    } else {
        ResourceStatus {
            mark: "[ ]",
            label: tr("Ready", "Pronto"),
            color: Color::Reset,
            reason: None,
        }
    }
}

fn resource_details(item: &Item, ex: &Exclusions, selected: &Selection) -> Vec<String> {
    let status = resource_status(item, ex, selected);
    let mut lines = vec![
        lf!("Resource: {}", "Risorsa: {}", item.name),
        lf!("ID: {}", "ID: {}", item.key()),
        lf!("Node: {}", "Nodo: {}", item.node),
        lf!("Type: {}", "Tipo: {}", item.label()),
        lf!("Status: {}", "Stato: {}", status.label),
        String::new(),
    ];
    if let Some(reason) = status.reason {
        lines.push(lf!("Reason: {reason}", "Motivo: {reason}"));
        if item.excluded(ex) {
            if let Some(problem) = &item.problem {
                lines.push(lf!(
                    "Discovery: {}",
                    "Rilevamento: {}",
                    crate::system::clean(problem)
                ));
            }
            lines.push(String::new());
            lines.push(tr(
                "X toggles the resource's exclusion. Parent exclusions must be changed on the parent. R reloads inventory.",
                "X cambia l'esclusione della risorsa. Le esclusioni ereditate si modificano sul padre. R rilegge l'inventario."
            ).into());
        } else {
            lines.push(String::new());
            lines.push(tr(
                "This resource cannot be selected. Review the condition above, then press R to rescan if the state changes.",
                "Questa risorsa non è selezionabile. Verifica la condizione indicata, poi premi R per rileggere se lo stato cambia."
            ).into());
        }
    } else {
        lines.push(tr(
            "No blocker found during discovery. Additional safety checks run when preparing the plan.",
            "Nessun blocco rilevato nell'inventario. Ulteriori verifiche di sicurezza avvengono durante la preparazione del piano."
        ).into());
    }
    lines
}

struct Picker {
    inv: Inventory,
    ex: Exclusions,
    selected: Selection,
    collapsed: BTreeSet<String>,
    focus: ListState,
    demo: bool,
    notice: String,
}

impl Picker {
    fn new(demo: bool, mut progress: impl FnMut(Option<(usize, usize)>, String)) -> Result<Self> {
        let ex = if demo {
            Exclusions::from(["ct/502".into()])
        } else {
            storage::load()?
        };
        let inv = if demo {
            engine::demo()
        } else {
            inventory::discover_with_progress(&ex, &mut progress)?
        };
        ensure!(!inv.items.is_empty(), tr("No resources", "Nessuna risorsa"));
        Ok(Self {
            inv,
            ex,
            selected: Selection::new(),
            collapsed: BTreeSet::new(),
            focus: ListState::default().with_selected(Some(0)),
            demo,
            notice: String::new(),
        })
    }
    fn visible_rows(&self) -> Vec<tree::Row> {
        tree::rows(&self.inv, &self.collapsed)
    }

    fn focused_index(&self) -> usize {
        let rows = self.visible_rows();
        rows[self
            .focus
            .selected()
            .unwrap_or_default()
            .min(rows.len() - 1)]
        .index
    }

    fn focus_key(&mut self, key: &str) {
        let rows = self.visible_rows();
        let mut target = Some(key.to_owned());
        while let Some(key) = target {
            if let Some(position) = rows
                .iter()
                .position(|row| self.inv.items[row.index].key() == key)
            {
                self.focus.select(Some(position));
                return;
            }
            // If a resource migrated under a folded parent, focus the nearest
            // visible ancestor instead of accidentally selecting another row.
            target = self
                .inv
                .items
                .iter()
                .find(|item| item.key() == key)
                .and_then(tree::parent_key);
        }
        self.focus.select(Some(0));
    }

    fn branch(&mut self, expand: bool) {
        let rows = self.visible_rows();
        let position = self
            .focus
            .selected()
            .unwrap_or_default()
            .min(rows.len() - 1);
        let row = &rows[position];
        let key = self.inv.items[row.index].key();
        if expand {
            if row.collapsed {
                self.collapsed.remove(&key);
            } else if row.has_children {
                self.focus.select(Some(position + 1));
            }
        } else if row.has_children && !row.collapsed {
            self.collapsed.insert(key);
        } else if let Some(parent) = row.parent {
            self.focus
                .select(rows.iter().position(|r| r.index == parent));
        }
    }

    fn adopt_view(&mut self, previous: &Self, keep_selection: bool) {
        self.collapsed = previous
            .collapsed
            .iter()
            .filter(|key| self.inv.items.iter().any(|i| i.key() == **key))
            .cloned()
            .collect();
        if keep_selection {
            self.selected = previous
                .selected
                .iter()
                .filter(|key| {
                    self.inv
                        .items
                        .iter()
                        .any(|i| i.key() == **key && i.problem.is_none() && !i.excluded(&self.ex))
                })
                .cloned()
                .collect();
        }
        self.focus_key(&previous.inv.items[previous.focused_index()].key());
    }

    fn hidden_selected(&self, rows: &[tree::Row]) -> usize {
        self.selected.len().saturating_sub(
            rows.iter()
                .filter(|row| self.selected.contains(&self.inv.items[row.index].key()))
                .count(),
        )
    }

    fn render(&mut self, f: &mut Frame) {
        let visible = self.visible_rows();
        self.focus.select(Some(
            self.focus
                .selected()
                .unwrap_or_default()
                .min(visible.len() - 1),
        ));
        let hints = hint_lines(
            &[
                ("↑↓", tr("Move", "Muovi"), BLUE),
                ("←→", tr("Fold/unfold", "Apri/chiudi"), BLUE),
                ("I", tr("Details", "Dettagli"), BLUE),
                (tr("Space", "Spazio"), tr("Select", "Seleziona"), ACTION),
                ("A", tr("All", "Tutti"), ACTION),
                ("D", "Docker", ACTION),
                ("X", tr("Toggle exclusion", "Escludi/riattiva"), CAUTION),
                ("G", tr("Settings", "Impostazioni"), SETTINGS),
                ("P", "Dry-run", BLUE),
                ("R", tr("Reload", "Rileggi"), BLUE),
                ("Q", tr("Quit", "Esci"), EXIT),
            ],
            f.area().width.saturating_sub(2),
        );
        let action = update_action(self.selected.len(), self.hidden_selected(&visible));
        let (body, footer) =
            title_with_action(f, &self.inv.status, self.demo, hints.len(), Some(action));
        let item = &self.inv.items[visible[self.focus.selected().unwrap_or_default()].index];
        let status = resource_status(item, &self.ex, &self.selected);
        let mut detail_line = vec![Span::styled(
            status.label,
            Style::new().fg(status.color).bold(),
        )];
        if let Some(reason) = &status.reason {
            detail_line.push(Span::raw(format!(": {reason}")));
        }
        let info = if self.notice.is_empty() {
            Line::from(format!("{} · {}", item.key(), item.label())).fg(BLUE)
        } else {
            Line::from(self.notice.as_str()).fg(CAUTION).bold()
        };
        // Full blocking reason remains available even when list rows are compact.
        let details = Paragraph::new(vec![Line::from(detail_line), info]).wrap(Wrap { trim: true });
        let detail_height = details
            .line_count(body.width)
            .min(4)
            .min(usize::from(body.height.saturating_sub(1))) as u16;
        let [area, detail_area] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(detail_height)]).areas(body);
        let width = area.width as usize;
        let compact = width < 59;
        let left_width = if compact {
            width.saturating_sub(2)
        } else {
            (width * 2 / 5).clamp(25, 48)
        };
        let rows: Vec<ListItem> = visible
            .iter()
            .map(|row| {
                let item = &self.inv.items[row.index];
                let state = resource_status(item, &self.ex, &self.selected);
                let name_style = if matches!(item.kind, Kind::Host) {
                    Style::new().bold()
                } else {
                    Style::new()
                };
                let branch = if row.collapsed {
                    "▸ "
                } else if row.has_children {
                    "▾ "
                } else {
                    "  "
                };
                let mut line = vec![
                    Span::styled(row.prefix.as_str(), Style::new().fg(BLUE)),
                    Span::styled(branch, Style::new().fg(BLUE).bold()),
                    Span::styled(state.mark, Style::new().fg(state.color).bold()),
                    Span::raw(" "),
                ];
                let suffix = if row.collapsed {
                    format!(" (+{})", row.hidden)
                } else {
                    String::new()
                };
                let name_width = left_width.saturating_sub(
                    line.iter().map(Span::width).sum::<usize>() + Span::raw(&suffix).width() + 1,
                );
                line.push(Span::styled(ellipsize(&item.name, name_width), name_style));
                if row.collapsed {
                    line.push(Span::styled(suffix, Style::new().fg(BLUE)));
                }
                if !compact {
                    let padding =
                        left_width.saturating_sub(line.iter().map(Span::width).sum::<usize>());
                    line.push(Span::raw(" ".repeat(padding)));
                    line.push(Span::styled(
                        format!("{:<11.11}", item.label()),
                        Style::new().fg(BLUE),
                    ));
                    line.push(Span::styled(
                        state.label,
                        Style::new().fg(state.color).bold(),
                    ));
                    if let Some(reason) = state.reason {
                        let remaining =
                            width.saturating_sub(5 + line.iter().map(Span::width).sum::<usize>());
                        if remaining > 0 {
                            line.push(Span::raw(format!(" · {}", ellipsize(&reason, remaining))));
                        }
                    }
                }
                ListItem::new(Line::from(line))
            })
            .collect();
        f.render_stateful_widget(
            List::new(rows)
                .highlight_symbol("› ")
                .highlight_style(Style::new().reversed()),
            area,
            &mut self.focus,
        );
        f.render_widget(details, detail_area);
        f.render_widget(Paragraph::new(hints), footer);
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

fn load_picker(t: &mut DefaultTerminal, demo: bool) -> Result<Picker> {
    busy(
        t,
        demo,
        tr("Inventory", "Inventario"),
        Activity::new(tr(
            "Discovering nodes, LXC and Compose services…",
            "Rilevamento nodi, LXC e servizi Compose…",
        )),
        |send| {
            Picker::new(demo, |counts, detail| {
                let _ = send.send(Activity { detail, counts });
            })
        },
    )
}

fn render_job_progress(f: &mut Frame, area: Rect, progress: &jobs::Progress) {
    let color = match progress.outcome {
        jobs::Outcome::Running if progress.failed > 0 => EXIT,
        jobs::Outcome::Running => BLUE,
        jobs::Outcome::Done => ACTION,
        jobs::Outcome::Stopped => EXIT,
    };
    let detail = match &progress.active {
        Some(key) => lf!("Running · {key}", "In corso · {key}"),
        None if progress.outcome == jobs::Outcome::Running && progress.failed > 0 => {
            tr("Stopping after failure…", "Interruzione dopo errore…").into()
        }
        None if progress.outcome == jobs::Outcome::Running
            && progress.total > 0
            && progress.verified == progress.total =>
        {
            tr("Finalizing job…", "Finalizzazione job…").into()
        }
        None if progress.outcome == jobs::Outcome::Running && progress.verified > 0 => {
            tr("Waiting for next resource…", "Attesa prossima risorsa…").into()
        }
        None if progress.outcome == jobs::Outcome::Running => {
            tr("Preparing job…", "Preparazione job…").into()
        }
        None if progress.outcome == jobs::Outcome::Done => {
            tr("Checks completed", "Verifiche completate").into()
        }
        None => tr("Stopped · check log", "Interrotto · controllare il log").into(),
    };
    let summary = lf!(
        "{} OK · {} failed · {} skipped",
        "{} OK · {} errori · {} saltate",
        count_label(progress.verified, progress.total),
        progress.failed,
        progress.skipped
    );
    let lines = vec![
        Line::from(detail).fg(color).bold(),
        meter(area, Some((progress.verified, progress.total)), 0, color),
        Line::from(summary).fg(color),
    ];
    f.render_widget(Paragraph::new(lines), area);
}

struct DisplayPanel<'a> {
    progress: Option<&'a jobs::Progress>,
    action: Option<Line<'a>>,
}

fn render_display(
    f: &mut Frame,
    demo: bool,
    heading: &str,
    lines: &[String],
    hints: &[Hint],
    offset: &mut u16,
    progress: Option<&jobs::Progress>,
) {
    render_panel(
        f,
        demo,
        heading,
        lines,
        hints,
        offset,
        DisplayPanel {
            progress,
            action: None,
        },
    );
}

fn render_panel(
    f: &mut Frame,
    demo: bool,
    heading: &str,
    lines: &[String],
    hints: &[Hint],
    offset: &mut u16,
    panel: DisplayPanel<'_>,
) {
    let mut keys = Vec::new();
    if !hints.is_empty() {
        keys.push(("↑↓", tr("Scroll", "Scorri"), BLUE));
        keys.extend_from_slice(hints);
    }
    let mut footer = hint_lines(&keys, f.area().width.saturating_sub(2));
    let (mut body, foot) = title_with_action(
        f,
        heading,
        demo,
        footer.len() + usize::from(!hints.is_empty()),
        panel.action,
    );
    if let Some(progress) = panel.progress {
        let [panel, log] =
            Layout::vertical([Constraint::Length(4), Constraint::Min(1)]).areas(body);
        render_job_progress(f, panel, progress);
        body = log;
    }
    let lines: Vec<Line> = lines
        .iter()
        .map(|s| {
            let color = if s.starts_with(tr("Status: Blocked", "Stato: Bloccato"))
                || s.contains("STOP")
                || s.contains("ERRORE")
                || s.contains("ERROR")
            {
                EXIT
            } else if s.starts_with(tr("Status: Excluded", "Stato: Escluso"))
                || s.contains("SALTATO")
                || s.contains("SKIPPED")
                || s.contains("Invariato")
                || s.contains("Unchanged")
            {
                CAUTION
            } else if s.contains("FINE") || s.contains("DONE") || s.contains("· OK") {
                ACTION
            } else if s.contains("· RUNNING") || s.contains("· IN CORSO") {
                BLUE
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
    if max > 0 && !hints.is_empty() {
        footer
            .push(Line::from(format!("{}/{}", u32::from(*offset) + 1, u32::from(max) + 1)).fg(LOW));
    }
    f.render_widget(Paragraph::new(footer), foot);
}

fn display(
    t: &mut DefaultTerminal,
    demo: bool,
    heading: &str,
    lines: &[String],
    hints: &[Hint],
    offset: &mut u16,
    progress: Option<&jobs::Progress>,
) -> Result<()> {
    t.draw(|f| render_display(f, demo, heading, lines, hints, offset, progress))?;
    Ok(())
}

fn inspect_resource(t: &mut DefaultTerminal, p: &Picker, index: usize) -> Result<bool> {
    let lines = resource_details(&p.inv.items[index], &p.ex, &p.selected);
    let mut off = 0;
    loop {
        display(
            t,
            p.demo,
            tr("Resource details", "Dettagli risorsa"),
            &lines,
            &back_hints(),
            &mut off,
            None,
        )?;
        match read_key()? {
            KeyCode::Esc | KeyCode::Char('i') => return Ok(false),
            KeyCode::Char('q') => return Ok(true),
            k => scroll(k, &mut off),
        }
    }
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
        let progress = jobs::progress(&log);
        let done = progress.outcome != jobs::Outcome::Running;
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
            &[(
                "Q",
                if done {
                    tr("Close", "Chiudi")
                } else {
                    tr(
                        "Close view (job continues)",
                        "Chiudi vista (il job continua)",
                    )
                },
                EXIT,
            )],
            &mut off,
            Some(&progress),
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

fn review_action(dry: bool, demo: bool, changed: usize) -> Line<'static> {
    if dry {
        Line::from(tr(
            "Preview only · Esc then U to prepare the update",
            "Solo anteprima · Esc poi U per preparare l'aggiornamento",
        ))
        .fg(BLUE)
        .bold()
    } else if changed == 0 {
        Line::from(tr(
            "No updates found · nothing to install",
            "Nessun aggiornamento disponibile · nulla da installare",
        ))
        .fg(ACTION)
        .bold()
    } else {
        Line::from(vec![
            primary_key(
                "S",
                if demo {
                    tr("Simulate update", "Simula aggiornamento")
                } else {
                    tr("Start update", "Avvia aggiornamento")
                },
            ),
            Span::raw(if demo {
                tr("  Demo only", "  Solo demo")
            } else {
                tr("  Apply reviewed changes", "  Applica modifiche verificate")
            }),
        ])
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
        tr("Update review", "Riepilogo aggiornamenti")
    };
    let mut off = 0;
    // Discard input buffered while preparing the plan, before confirmation.
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }
    loop {
        let mut prompt = back_hints().to_vec();
        if can_apply && demo {
            prompt.insert(0, ("E", tr("Test failure", "Prova errore"), CAUTION));
        }
        let title = lf!(
            "{heading} · {total} changes",
            "{heading} · {total} modifiche"
        );
        t.draw(|f| {
            render_panel(
                f,
                demo,
                &title,
                &lines,
                &prompt,
                &mut off,
                DisplayPanel {
                    progress: None,
                    action: Some(review_action(dry, demo, total)),
                },
            )
        })?;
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
                return simulate(t, steps, fail);
            }

            _ => scroll(k, &mut off),
        }
    }
}

// Demo exercises the same progress view, without touching any cluster.
fn simulate(t: &mut DefaultTerminal, steps: &[Step], fail: bool) -> Result<bool> {
    let changed = steps.iter().filter(|s| s.changed).collect::<Vec<_>>();
    let total = changed.len();
    let mut log = changed
        .iter()
        .map(|s| lf!("PLAN · {}\n", "PIANO · {}\n", s.line()))
        .collect::<String>();
    for (i, step) in changed.iter().enumerate() {
        let prefix = format!("{}/{} · {}", i + 1, total, step.key);
        if fail && i > 0 {
            log.push_str(&lf!("{prefix} · SKIPPED\n", "{prefix} · SALTATO\n"));
            continue;
        }
        log.push_str(&lf!("{prefix} · RUNNING\n", "{prefix} · IN CORSO\n"));
        let lines = log.lines().map(String::from).collect::<Vec<_>>();
        let mut off = u16::MAX;
        display(
            t,
            true,
            tr("Simulating", "Simulazione"),
            &lines,
            &[],
            &mut off,
            Some(&jobs::progress(&log)),
        )?;
        thread::sleep(Duration::from_millis(450));
        log.push_str(&format!(
            "{prefix} · {}\n",
            if fail {
                tr("ERROR · health check", "ERRORE · healthcheck")
            } else {
                tr("OK · check passed", "OK · verifica superata")
            }
        ));
    }
    log.push_str(if fail {
        tr(
            "STOP · simulation stopped\n",
            "STOP · simulazione interrotta\n",
        )
    } else {
        tr(
            "DONE · simulation complete\n",
            "FINE · simulazione conclusa\n",
        )
    });
    let progress = jobs::progress(&log);
    let mut lines = log.lines().map(String::from).collect::<Vec<_>>();
    lines.push(tr("No changes made.", "Nessuna modifica.").into());
    let mut off = u16::MAX;
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }
    loop {
        display(
            t,
            true,
            tr("Simulated result", "Esito simulato"),
            &lines,
            &back_hints(),
            &mut off,
            Some(&progress),
        )?;
        match read_key()? {
            KeyCode::Esc => return Ok(false),
            KeyCode::Char('q') => return Ok(true),
            k => scroll(k, &mut off),
        }
    }
}

const LANGUAGES: [Language; 2] = [Language::English, Language::Italian];

fn render_settings(f: &mut Frame, demo: bool, focus: &mut ListState, notice: &str) {
    let hints = hint_lines(
        &[
            ("↑↓", tr("Choose", "Scegli"), BLUE),
            (tr("Enter", "Invio"), tr("Save", "Salva"), ACTION),
            ("Esc", tr("Back", "Indietro"), BLUE),
        ],
        f.area().width.saturating_sub(2),
    );
    let (body, footer) = title(f, tr("Settings", "Impostazioni"), demo, hints.len());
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
                Span::styled(mark, Style::new().fg(if active { ACTION } else { LOW })),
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
            .fg(CAUTION)
            .wrap(Wrap { trim: false }),
        note,
    );
    f.render_widget(Paragraph::new(hints), footer);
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
    let mut p = load_picker(t, demo)?;
    p.notice = notice;
    loop {
        t.draw(|f| p.render(f))?;
        let visible = p.visible_rows();
        let position = p
            .focus
            .selected()
            .unwrap_or_default()
            .min(visible.len() - 1);
        let i = visible[position].index;
        let item = &p.inv.items[i];
        let k = read_key()?;
        p.notice.clear();
        match k {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
            KeyCode::Up | KeyCode::Char('k') => p.focus.select(Some(position.saturating_sub(1))),
            KeyCode::Down | KeyCode::Char('j') => {
                p.focus.select(Some((position + 1).min(visible.len() - 1)))
            }
            KeyCode::Left => p.branch(false),
            KeyCode::Right => p.branch(true),
            KeyCode::Home => p.focus.select(Some(0)),
            KeyCode::End => p.focus.select(Some(visible.len() - 1)),
            KeyCode::Char('i') => {
                if inspect_resource(t, &p, i)? {
                    return Ok(());
                }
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
                    if demo {
                        p.inv = engine::demo();
                    } else {
                        // Re-read human-readable discovery reasons in the new language.
                        // Keep only selections that remain eligible; never alter a confirmed plan.
                        match load_picker(t, false) {
                            Ok(mut next) => {
                                next.adopt_view(&p, true);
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
                if demo {
                    p.inv = engine::demo();
                    p.selected.clear();
                } else {
                    let mut next = load_picker(t, false)?;
                    next.adopt_view(&p, false);
                    p = next;
                }
            }
            KeyCode::Char(' ') if item.problem.is_none() && !item.excluded(&p.ex) => {
                let key = item.key();
                if !p.selected.remove(&key) {
                    p.selected.insert(key);
                }
            }
            KeyCode::Char(' ') => {
                // Attempts to select an unavailable resource must explain why.
                if inspect_resource(t, &p, i)? {
                    return Ok(());
                }
            }
            KeyCode::Enter | KeyCode::Char('u' | 'p') => {
                if p.selected.is_empty() {
                    p.notice = tr(
                        "Select at least one resource",
                        "Seleziona almeno una risorsa",
                    )
                    .into();
                    continue;
                }
                let dry = k == KeyCode::Char('p');
                let result = busy(
                    t,
                    demo,
                    if dry {
                        "Dry-run"
                    } else {
                        tr("Preparing", "Preparazione")
                    },
                    Activity::counted(
                        tr("Checking selection…", "Verifica selezione…"),
                        0,
                        p.selected.len(),
                    ),
                    |send| {
                        let total = p.selected.len();
                        let mut completed = 0;
                        let steps = engine::plan(&p.inv, &p.selected, &p.ex, !dry, demo, |key| {
                            let _ = send.send(Activity::counted(
                                lf!("Checking {key}…", "Verifica di {key}…"),
                                completed,
                                total,
                            ));
                            // Slow only the simulated checks so the demo shows the bar.
                            if demo {
                                thread::sleep(Duration::from_millis(250));
                            }
                            completed += 1;
                        })?;
                        let _ = send.send(Activity::counted(
                            tr("Review ready", "Riepilogo pronto"),
                            total,
                            total,
                        ));
                        Ok(steps)
                    },
                );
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
                                &back_hints(),
                                &mut off,
                                None,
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
        match busy(
            t,
            false,
            "Moxsmith",
            Activity::new(tr("Checking for updates…", "Controllo aggiornamenti…")),
            |_| update::check(),
        ) {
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
                        &[
                            ("U", tr("Update Moxsmith", "Aggiorna Moxsmith"), ACTION),
                            (
                                tr("Enter/Esc", "Invio/Esc"),
                                tr("Continue", "Continua"),
                                BLUE,
                            ),
                            ("Q", tr("Quit", "Esci"), EXIT),
                        ],
                        &mut off,
                        None,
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
    fn progress_bar_reflects_completed_resources() {
        let area = Rect::new(0, 0, 20, 1);
        let half = meter(area, Some((1, 2)), 0, BLUE);
        assert_eq!(half.spans[1].content, "█".repeat(10));
        assert_eq!(half.width(), 20);
        assert_eq!(meter(area, Some((0, 4)), 0, BLUE).spans[1].width(), 0);
        assert_eq!(meter(area, Some((4, 4)), 0, BLUE).spans[1].width(), 20);
        assert_ne!(meter(area, None, 0, BLUE), meter(area, None, 4, BLUE));
        assert_eq!(meter(Rect::default(), None, 0, BLUE).width(), 0);
        assert_eq!(count_label(2, 3), "2/3 · 66%");
    }

    #[test]
    fn colored_keys_and_job_result_render_in_both_languages() {
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let hints = [
            ("S", "Confirm", ACTION),
            ("X", "Exclude", CAUTION),
            ("Q", "Quit", EXIT),
        ];
        let rows = hint_lines(&hints, 18);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].spans[0].style.bg, Some(Color::LightGreen));
        assert_eq!(rows[0].spans[0].style.fg, Some(Color::Black));
        assert_eq!(rows[0].spans[0].content, "[S]");
        assert_eq!(rows[1].spans[0].style.bg, Some(CAUTION));
        assert_eq!(rows[2].spans[0].style.bg, Some(EXIT));
        let progress = jobs::progress(
            "PLAN · first\nPLAN · second\nPLAN · third\n1/3 · first · OK · verified\n2/3 · second · ERROR · failed\n3/3 · third · SKIPPED\nSTOP · failed\n",
        );
        for language in [Language::English, Language::Italian] {
            locale::set(language);
            let mut off = 0;
            t.draw(|f| {
                render_display(
                    f,
                    true,
                    "Result",
                    &[],
                    &back_hints(),
                    &mut off,
                    Some(&progress),
                )
            })
            .unwrap();
            let b = t.backend().buffer();
            let text = b.content.iter().map(|c| c.symbol()).collect::<String>();
            assert!(text.contains("1/3 · 33% OK"));
            assert!(text.contains(tr("1 failed · 1 skipped", "1 errori · 1 saltate")));
            assert!(b.content.iter().any(|c| c.symbol() == "█" && c.fg == EXIT));
        }
        locale::set(Language::English);
    }

    #[test]
    fn tree_focus_and_hidden_selections() {
        let mut p = Picker::new(true, |_, _| {}).unwrap();
        p.select(false);
        let all_selected = p.selected.clone();
        let original = p.visible_rows().len();
        p.branch(false); // close the first node
        let rows = p.visible_rows();
        assert_eq!(rows.len(), original - 4);
        assert_eq!(p.focused_index(), 0);
        assert_eq!(p.selected, all_selected); // folding is visual only
        assert_eq!(p.hidden_selected(&rows), 3);
        assert!(
            update_action(p.selected.len(), p.hidden_selected(&rows))
                .to_string()
                .contains("3 hidden")
        );
        p.branch(true); // reopen first node
        assert_eq!(p.visible_rows().len(), original);
        p.branch(true); // first child
        assert_eq!(p.inv.items[p.focused_index()].key(), "ct/501");
        p.branch(false); // close this LXC
        assert_eq!(p.hidden_selected(&p.visible_rows()), 2);
        p.branch(false); // move back to parent
        assert_eq!(p.inv.items[p.focused_index()].key(), "node/node-alpha");
        p.focus_key("compose/501/webstack/frontend"); // nearest visible ancestor
        assert_eq!(p.inv.items[p.focused_index()].key(), "ct/501");
        let mut t = Terminal::new(TestBackend::new(108, 24)).unwrap();
        t.draw(|f| p.render(f)).unwrap();
        let text = t
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(
            text.contains("▸") && text.contains("(+2)") && text.contains("2 hidden"),
            "{text}"
        );
        assert!(!text.contains("webstack/frontend"));
        assert!(text.contains("[U] Update"));
        let mut next = Picker::new(true, |_, _| {}).unwrap();
        next.adopt_view(&p, true);
        assert_eq!(next.collapsed, p.collapsed);
        assert_eq!(next.selected, p.selected);
        assert_eq!(next.inv.items[next.focused_index()].key(), "ct/501");
    }

    #[test]
    fn update_and_confirmation_actions_are_explicit() {
        for language in [Language::English, Language::Italian] {
            locale::set(language);
            let mut p = Picker::new(true, |_, _| {}).unwrap();
            let mut t = Terminal::new(TestBackend::new(42, 12)).unwrap();
            t.draw(|f| p.render(f)).unwrap();
            let text = t
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains(tr("[U] Update", "[U] Aggiorna")));
            assert!(
                review_action(false, false, 1)
                    .to_string()
                    .contains(tr("[S] Start update", "[S] Avvia aggiornamento"))
            );
            assert!(!review_action(false, false, 0).to_string().contains("[S]"));
            assert!(!review_action(true, false, 1).to_string().contains("[S]"));
        }
        locale::set(Language::English);
    }

    #[test]
    fn blocked_reason_visible_and_full_details_available() {
        for language in [Language::English, Language::Italian] {
            locale::set(language);
            let mut p = Picker::new(true, |_, _| {}).unwrap();
            let index = p
                .inv
                .items
                .iter()
                .position(|i| i.key() == "compose/503/sample-app/worker")
                .unwrap();
            p.focus_key("compose/503/sample-app/worker");
            p.select(false);
            let item = &p.inv.items[index];
            assert!(!p.selected.contains(&item.key()));
            let reason = tr(
                "Container health check: unhealthy",
                "Healthcheck container: unhealthy",
            );
            let details = resource_details(item, &p.ex, &p.selected).join("\n");
            assert!(details.contains(reason));
            assert!(details.contains(tr("Status: Blocked", "Stato: Bloccato")));
            let mut t = Terminal::new(TestBackend::new(120, 24)).unwrap();
            t.draw(|f| p.render(f)).unwrap();
            let text = t
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(
                text.contains(&format!("{} · {reason}", tr("Blocked", "Bloccato"))),
                "{text}"
            );
            assert!(text.contains(&format!("{}: {reason}", tr("Blocked", "Bloccato"))));
            assert!(text.contains(tr("[I] Details", "[I] Dettagli")));
            let mut t = Terminal::new(TestBackend::new(42, 12)).unwrap();
            t.draw(|f| p.render(f)).unwrap();
            let text = t
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains(tr("[I] Details", "[I] Dettagli")));
        }
        locale::set(Language::English);
    }

    #[test]
    fn excluded_descendants_show_parent_rule() {
        let p = Picker::new(true, |_, _| {}).unwrap();
        let compose = p
            .inv
            .items
            .iter()
            .find(|i| i.key() == "compose/501/webstack/frontend")
            .unwrap();
        let ex = Exclusions::from(["ct/501".into()]);
        let state = resource_status(compose, &ex, &p.selected);
        assert_eq!(state.label, "Excluded");
        assert_eq!(state.reason.as_deref(), Some("Parent LXC 501 is excluded"));
    }

    #[test]
    fn settings_and_inventory_follow_language() {
        let mut picker = Picker::new(true, |_, _| {}).unwrap();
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
        let mut p = Picker::new(true, |_, _| {}).unwrap();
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
