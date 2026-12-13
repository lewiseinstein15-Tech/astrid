//! The Agent OS surface: a themed, streaming transcript with receipt cards,
//! a capability rail (providers / tools by category / MCP / plugins), live
//! approval flow, and an input loop. One hue per role — see `theme.rs`.

use crate::ApprovalBridge;
use crate::theme::{self, Palette};
use astrid_core::{Event, NarrationKind, SmallTalkFacts, SmallTalkPicker, TurnOutcome};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};

/// Static facts rendered in the right rail.
#[derive(Clone)]
pub struct TuiStatus {
    pub agent_name: String,
    pub session_id: String,
    pub provider_desc: String,
    pub profile: String,
    pub tool_names: Vec<String>,
    pub skill_count: usize,
    pub agent_count: usize,
    pub memory_pages: usize,
    pub data_dir: String,
    pub hook_count: usize,
    /// Startup theme name (from config; `/theme` switches live).
    pub theme: String,
    /// One line per provider rung: `id: state`.
    pub ladder_summary: Vec<String>,
    /// One line per MCP server: connection state + tool count.
    pub mcp_lines: Vec<String>,
    /// Number of loaded manifest plugins.
    pub plugin_count: usize,
    /// `Some("OpenHands")` when an external runtime owns agents/skills/MCP/plugins.
    pub managed_by: Option<String>,
}

enum UiKey {
    Char(char),
    Enter,
    Backspace,
    CtrlC,
    Esc,
    PageUp,
    PageDown,
    End,
    Other,
}

const SPINNER: [&str; 4] = ["◐", "◓", "◑", "◒"];

/// Inline markdown tokenizer: **bold**, `code`, and bare URLs. One pass,
/// non-overlapping; everything between stays in the base style.
fn inline_spans(
    text: &str,
    base: ratatui::style::Style,
    bold: ratatui::style::Style,
    code: ratatui::style::Style,
    link: ratatui::style::Style,
) -> Vec<ratatui::text::Span<'static>> {
    use ratatui::text::Span;
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"(\*\*[^*]+\*\*|`[^`]+`|https?://[^\s)>,]+)").unwrap()
    });
    let mut spans = Vec::new();
    let mut last = 0usize;
    for m in re.find_iter(text) {
        if m.start() > last {
            spans.push(Span::styled(text[last..m.start()].to_string(), base));
        }
        let hit = m.as_str();
        if let Some(inner) = hit.strip_prefix("**").and_then(|s| s.strip_suffix("**")) {
            spans.push(Span::styled(inner.to_string(), bold));
        } else if let Some(inner) = hit.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
            spans.push(Span::styled(inner.to_string(), code));
        } else {
            spans.push(Span::styled(hit.to_string(), link));
        }
        last = m.end();
    }
    if last < text.len() {
        spans.push(Span::styled(text[last..].to_string(), base));
    }
    spans
}

#[derive(Clone)]
struct Model {
    status: TuiStatus,
    pal: Palette,
    /// Completed transcript lines (static history).
    lines: Vec<ratatui::text::Line<'static>>,
    /// In-flight assistant streaming buffer (None when idle).
    stream_buf: String,
    streaming: bool,
    /// Full text of the in-flight answer (raw markdown) — the clean block is
    /// rendered from this at flush time, replacing the raw typing lines.
    answer_raw: String,
    /// Index into `lines` where this answer's raw stream lines start.
    /// usize::MAX = no answer in flight.
    answer_start: usize,
    /// In-flight reasoning buffer.
    thinking_buf: String,
    /// Scroll offset from the top of the (wrapped) transcript.
    scroll: usize,
    /// Follow the newest lines automatically; disabled by PageUp.
    follow_tail: bool,
    ticks: usize,
    turn_active: bool,
    input: String,
    pending_approval: Option<(String, String)>,
    turns_seen: bool,
    last_outcome: Option<String>,
    model_calls_total: usize,
    tool_calls_total: usize,
    /// #9: cumulative wrapped height per line boundary at `wrap_w` —
    /// `prefix[i]` is the total wrapped height of lines[0..=i]. Appended
    /// incrementally on push; fully rebuilt only on a width change.
    wrap_prefix: Vec<usize>,
    wrap_w: u16,
    /// #9: draw only when something changed — events, input, scroll, or a
    /// spinner tick while a turn is busy. Idle frames cost zero.
    dirty: bool,
    /// #9: the right rail is static per status/palette/totals — cached and
    /// rebuilt only when its version key changes.
    rail_cache: (Vec<ratatui::text::Line<'static>>, u64),
}

/// Starter prompts shown in the welcome pane; keys 1-3 fill the input.
const STARTERS: [&str; 3] = [
    "what tools do you have?",
    "run ls in the sandbox and show me the receipts",
    "remember that I prefer concise answers",
];

impl Model {
    fn new(status: TuiStatus) -> Self {
        let pal = theme::by_name(&status.theme);
        Self {
            status,
            pal,
            lines: Vec::new(),
            stream_buf: String::new(),
            streaming: false,
            answer_raw: String::new(),
            answer_start: usize::MAX,
            thinking_buf: String::new(),
            scroll: 0,
            follow_tail: true,
            ticks: 0,
            turn_active: false,
            turns_seen: false,
            input: String::new(),
            pending_approval: None,
            last_outcome: None,
            model_calls_total: 0,
            tool_calls_total: 0,
            wrap_prefix: Vec::new(),
            wrap_w: 0,
            dirty: true,
            rail_cache: (Vec::new(), u64::MAX),
        }
    }

    /// #9 (fixes 3+4): the wrapped height of one line at `w` columns.
    fn line_height(l: &ratatui::text::Line<'_>, w: u16) -> usize {
        l.width().div_ceil(w.max(1) as usize).max(1)
    }

    /// #9 (fix 4): keep the wrap prefix-sum in sync at `width` — O(new
    /// lines) after a push, O(n) only on a resize.
    fn sync_wrap_prefix(&mut self, width: u16) {
        if width == 0 {
            return;
        }
        if width != self.wrap_w {
            self.wrap_w = width;
            self.wrap_prefix.clear();
        }
        let mut total = *self.wrap_prefix.last().unwrap_or(&0);
        while self.wrap_prefix.len() < self.lines.len() {
            let h = Self::line_height(&self.lines[self.wrap_prefix.len()], width);
            total += h;
            self.wrap_prefix.push(total);
        }
        // Truncations (flush_stream drops raw typing lines) rebuild from
        // scratch — rare, once per turn.
        if self.wrap_prefix.len() > self.lines.len() {
            self.wrap_prefix.clear();
            let mut t = 0;
            for l in &self.lines {
                t += Self::line_height(l, width);
                self.wrap_prefix.push(t);
            }
        }
    }

    /// The line index whose wrapped rows contain `row` (prefix search).
    fn line_at_row(&self, row: usize) -> usize {
        self.wrap_prefix.partition_point(|&h| h <= row)
    }

    fn push(&mut self, line: ratatui::text::Line<'static>) {
        self.lines.push(line);
    }

    fn info(&mut self, text: impl Into<String>) {
        self.push(ratatui::text::Line::styled(text.into(), self.pal.dim()));
    }

    /// Append streamed content: the full text is kept in `answer_raw` for the
    /// final clean render; newline-split raw lines give the live typing look.
    fn stream_append(&mut self, text: &str) {
        self.streaming = true;
        self.thinking_buf.clear();
        if self.answer_start == usize::MAX {
            self.answer_start = self.lines.len();
        }
        self.answer_raw.push_str(text);
        let mut parts = text.split('\n').peekable();
        while let Some(part) = parts.next() {
            self.stream_buf.push_str(part);
            if parts.peek().is_some() {
                let done = std::mem::take(&mut self.stream_buf);
                let style = self.pal.italic(self.pal.assistant);
                self.push(ratatui::text::Line::styled(done, style));
            }
        }
    }

    /// #9 (fixes 1+3): the VISIBLE transcript window — only the lines the
    /// viewport can show, cloned from the tail or around the scroll row.
    /// Returns (window, wrapped rows to skip inside the first line) so the
    /// Paragraph renders exactly the rows the old full-content + scroll
    /// path showed, at O(viewport) instead of O(transcript).
    fn transcript_window(
        &mut self,
        pane_w: u16,
        pane_h: usize,
    ) -> (Vec<ratatui::text::Line<'static>>, usize, usize) {
        self.sync_wrap_prefix(pane_w);
        // Live tail lines (thinking indicator / streaming cursor) ride
        // below the transcript; their wrapped heights join the accounting.
        let mut tail: Vec<ratatui::text::Line<'static>> = Vec::new();
        if !self.thinking_buf.is_empty() {
            let head = truncate(&self.thinking_buf, 400);
            tail.push(ratatui::text::Line::styled(
                format!("◌ thinking… {head}"),
                self.pal.italic(self.pal.dim),
            ));
        }
        if self.streaming || !self.stream_buf.is_empty() {
            tail.push(ratatui::text::Line::styled(
                format!("▍{}", self.stream_buf),
                self.pal.italic(self.pal.assistant),
            ));
        }
        let tail_h: usize = tail
            .iter()
            .map(|l| Self::line_height(l, pane_w))
            .sum();
        let total_h = self
            .wrap_prefix
            .last()
            .copied()
            .unwrap_or(0)
            .saturating_add(tail_h);
        let max_scroll = total_h.saturating_sub(pane_h);
        if self.follow_tail || self.scroll >= max_scroll {
            self.follow_tail = true;
            self.scroll = max_scroll;
        }
        // Which wrapped row the window starts at, and which SOURCE line
        // contains it.
        let start_row = self.scroll.min(total_h);
        let start_line = self.line_at_row(start_row);
        let line_start_row = if start_line == 0 {
            0
        } else {
            self.wrap_prefix[start_line - 1]
        };
        let skip_inside = start_row.saturating_sub(line_start_row);
        // Cover pane_h rows from the window start (plus one margin line so
        // a partially visible wrapped line is not clipped).
        let need_rows = pane_h + skip_inside + 1;
        let mut rows = 0usize;
        let mut end_line = start_line;
        while end_line < self.lines.len() && rows < need_rows {
            rows += Self::line_height(&self.lines[end_line], pane_w);
            end_line += 1;
        }
        if rows < need_rows {
            // The tail lines extend past the transcript lines.
            let mut window: Vec<ratatui::text::Line<'static>> =
                self.lines[start_line..].to_vec();
            window.extend(tail);
            return (window, skip_inside, total_h);
        }
        (self.lines[start_line..end_line].to_vec(), skip_inside, total_h)
    }

    /// #9 (fix 5): the rail's own lines. Depends only on static status,
    /// the palette, and the turn totals — everything else is caching
    /// (see `rail_lines`).
    fn build_rail_lines(&self) -> Vec<ratatui::text::Line<'static>> {
        use ratatui::style::{Modifier, Style};
        use ratatui::text::{Line, Span};
    let mut rail: Vec<Line<'static>> = Vec::new();
    let section = |text: &str| {
        Line::from(Span::styled(
            format!("── {text} ──"),
            Style::default().fg(self.pal.accent).add_modifier(Modifier::BOLD),
        ))
    };
    rail.push(section("session"));
    rail.push(Line::styled(
        format!("id      {}", truncate(&self.status.session_id, 26)),
        self.pal.fg(self.pal.info),
    ));
    rail.push(Line::styled(
        format!("data    {}", self.status.data_dir),
        self.pal.fg(self.pal.info),
    ));
    rail.push(Line::styled(
        format!("profile {}", self.status.profile),
        self.pal.fg(self.pal.info),
    ));
    rail.push(Line::styled(
        format!(
            "backend {}",
            self.status.managed_by.as_deref().unwrap_or("native")
        ),
        self.pal.fg(self.pal.info),
    ));

    rail.push(section("providers"));
    for rung in &self.status.ladder_summary {
        let (name, state) = rung.split_once(": ").unwrap_or((rung.as_str(), "?"));
        let state_color = match state {
            "configured" => self.pal.ok,
            "unconfigured" => self.pal.dim,
            _ => self.pal.refused,
        };
        rail.push(Line::from(vec![
            Span::styled("  ● ", Style::default().fg(state_color)),
            Span::styled(
                truncate(name.split(" @ ").next().unwrap_or(name), 24),
                self.pal.fg(self.pal.assistant),
            ),
            Span::styled(format!(" {state}"), self.pal.fg(state_color)),
        ]));
    }

    rail.push(section("capabilities"));
    if let Some(owner) = &self.status.managed_by {
        rail.push(Line::styled(
            "agents · skills · plugins",
            self.pal.fg(self.pal.info),
        ));
        rail.push(Line::styled(
            format!("managed by {owner}"),
            self.pal.fg(self.pal.accent),
        ));
    } else {
        rail.push(Line::styled(
            format!(
                "agents {} · skills {} · hooks {}",
                self.status.agent_count, self.status.skill_count, self.status.hook_count
            ),
            self.pal.fg(self.pal.info),
        ));
    }
    rail.push(Line::styled(
        format!(
            "memory {} pages · turns {}",
            self.status.memory_pages,
            self.last_outcome.as_deref().unwrap_or("—")
        ),
        self.pal.fg(self.pal.info),
    ));

    rail.push(section("tools by family"));
    if self.status.tool_names.is_empty() {
        rail.push(Line::styled("  none configured", self.pal.dim()));
    }
    for (family, tools) in grouped_tools(&self.status.tool_names) {
        let color = self.pal.tool_color(&tools[0]);
        rail.push(Line::from(vec![
            Span::styled("  ● ".to_string(), Style::default().fg(color)),
            Span::styled(
                format!("{family} ({})", tools.len()),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {}", truncate(&tools.join(", "), 120)),
                self.pal.dim(),
            ),
        ]));
    }

    if !self.status.mcp_lines.is_empty() {
        rail.push(section("mcp servers"));
        for l in &self.status.mcp_lines {
            let color = if l.contains("managed by") || l.contains("OpenHands") {
                self.pal.info
            } else if l.contains("✓") {
                self.pal.tool_mcp
            } else {
                self.pal.refused
            };
            rail.push(Line::from(vec![
                Span::styled("  ● ", Style::default().fg(color)),
                Span::styled(truncate(l, 34), self.pal.fg(self.pal.info)),
            ]));
        }
    }
    if self.status.plugin_count > 0 {
        rail.push(section("plugins"));
        rail.push(Line::styled(
            format!("  {} loaded from plugins/", self.status.plugin_count),
            self.pal.fg(self.pal.tool_plugin),
        ));
    }

    if let Some((tool, details)) = &self.pending_approval {
        rail.push(Line::from(""));
        rail.push(Line::styled(
            format!("? APPROVAL: {tool}"),
            Style::default()
                .fg(self.pal.approval)
                .add_modifier(Modifier::BOLD),
        ));
        rail.push(Line::styled(details.clone(), self.pal.fg(self.pal.approval)));
        rail.push(Line::styled("  y approve · n/esc deny", self.pal.dim()));
    }

        rail
    }


    /// #9 (fix 5): cached rail — rebuilt only when the version key
    /// (palette, totals, last outcome) changes.
    fn rail_lines(&mut self) -> Vec<ratatui::text::Line<'static>> {
        let version = self.rail_version_key();
        if self.rail_cache.1 != version {
            self.rail_cache = (self.build_rail_lines(), version);
        }
        self.rail_cache.0.clone()
    }

    fn rail_version_key(&self) -> u64 {
        // A stable-enough mix of everything the rail shows that can change.
        let mut v: u64 = 0xcbf29ce484222325;
        for part in [
            self.pal.name.as_bytes(),
            self.last_outcome.as_deref().unwrap_or("").as_bytes(),
            self.status.session_id.as_bytes(),
        ] {
            for b in part {
                v ^= *b as u64;
                v = v.wrapping_mul(0x100000001b3);
            }
        }
        v ^= (self.model_calls_total as u64) << 8;
        v ^= (self.tool_calls_total as u64) << 24;
        v ^= self.status.memory_pages as u64;
        v
    }

    /// Close the in-flight answer: drop the raw typing lines and render the
    /// full text as a clean, structured block (headings, bullets, code,
    /// inline bold/links) so the finished response reads like a document.
    fn flush_stream(&mut self) {
        if self.answer_start != usize::MAX || !self.answer_raw.is_empty() {
            if self.answer_start != usize::MAX && self.answer_start <= self.lines.len() {
                self.lines.truncate(self.answer_start);
            }
            let full = std::mem::take(&mut self.answer_raw);
            for line in self.render_answer_block(&full) {
                self.push(line);
            }
        }
        self.stream_buf.clear();
        self.streaming = false;
        self.thinking_buf.clear();
        self.answer_start = usize::MAX;
    }

    /// Render an answer as a document-style block: an agent header rule, then
    /// headings, bullets, numbered lists, block quotes, fenced code and
    /// paragraphs with inline markdown styling.
    fn render_answer_block(&self, text: &str) -> Vec<ratatui::text::Line<'static>> {
        use ratatui::text::{Line, Span};
        use ratatui::style::{Modifier, Style};

        let base = self.pal.fg(self.pal.assistant);
        let bold = Style::default().fg(self.pal.assistant).add_modifier(Modifier::BOLD);
        let code = Style::default().fg(self.pal.info).add_modifier(Modifier::ITALIC);
        let link = Style::default().fg(self.pal.accent);
        let accent_bold = Style::default().fg(self.pal.accent).add_modifier(Modifier::BOLD);

        let mut out = Vec::new();
        out.push(Line::from(""));
        out.push(Line::from(vec![
            Span::styled("▌ ", accent_bold),
            Span::styled("astrid", accent_bold),
        ]));

        let mut in_code = false;
        for raw in text.lines() {
            let line = raw.trim_end();
            if let Some(rest) = line.trim_start().strip_prefix("```") {
                if rest.is_empty() || line.trim_start().starts_with("```") {
                    in_code = !in_code;
                    continue;
                }
            }
            if in_code {
                out.push(Line::from(vec![
                    Span::styled("  │ ", self.pal.fg(self.pal.border_focus)),
                    Span::styled(line.to_string(), code),
                ]));
                continue;
            }
            if line.is_empty() {
                out.push(Line::from(""));
                continue;
            }

            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                let heading = trimmed.trim_start_matches('#').trim();
                out.push(Line::from(vec![
                    Span::styled("▌ ", accent_bold),
                    Span::styled(heading.to_string(), accent_bold),
                ]));
            } else if let Some(rest) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
                let mut spans = vec![Span::styled("  • ", self.pal.bold(self.pal.accent))];
                spans.extend(inline_spans(rest, base, bold, code, link));
                out.push(Line::from(spans));
            } else if let Some(rest) = trimmed.strip_prefix("> ") {
                let mut spans = vec![Span::styled("  ❝ ", self.pal.italic(self.pal.info))];
                spans.extend(inline_spans(rest, self.pal.italic(self.pal.info), bold, code, link));
                out.push(Line::from(spans));
            } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                out.push(Line::from(vec![
                    Span::styled("  ", base),
                    Span::styled(trimmed.to_string(), link),
                ]));
            } else {
                let mut spans = vec![Span::styled("  ", base)];
                spans.extend(inline_spans(trimmed, base, bold, code, link));
                out.push(Line::from(spans));
            }
        }
        out.push(Line::from(""));
        out
    }

    fn narrate(&mut self, kind: NarrationKind, text: &str) {
        let (icon, color) = match kind {
            NarrationKind::Ack => ("✦", self.pal.ack),
            NarrationKind::Progress => ("»", self.pal.progress),
            NarrationKind::Finding => ("◈", self.pal.finding),
            NarrationKind::Decision => ("➤", self.pal.decision),
            NarrationKind::Completion => ("✓", self.pal.completion),
        };
        let mut spans = Vec::new();
        spans.push(ratatui::text::Span::styled(
            format!("{icon} "),
            self.pal.bold(color),
        ));
        spans.push(ratatui::text::Span::styled("astrid ", self.pal.dim()));
        spans.push(ratatui::text::Span::styled(
            text.to_string(),
            self.pal.italic(color),
        ));
        self.push(ratatui::text::Line::from(spans));
    }
}

/// Run the TUI until the session closes the input channel or the user quits.
pub async fn run_app(
    mut events: broadcast::Receiver<Event>,
    input_tx: mpsc::Sender<String>,
    approvals: Arc<ApprovalBridge>,
    cancel: Arc<AtomicBool>,
    status: TuiStatus,
) -> astrid_core::Result<()> {
    let mut terminal = ratatui::init();
    let res = app_loop(
        &mut terminal,
        &mut events,
        input_tx,
        approvals,
        cancel,
        status,
    )
    .await;
    ratatui::restore();
    res
}

async fn app_loop(
    terminal: &mut ratatui::DefaultTerminal,
    events: &mut broadcast::Receiver<Event>,
    input_tx: mpsc::Sender<String>,
    approvals: Arc<ApprovalBridge>,
    cancel: Arc<AtomicBool>,
    status: TuiStatus,
) -> astrid_core::Result<()> {
    let (key_tx, mut key_rx) = mpsc::channel::<UiKey>(64);
    spawn_input_thread(key_tx);

    let mut m = Model::new(status);
    m.info(format!(
        "Astrid Agent OS session {} — data in {} — /help for commands, /theme for palettes",
        m.status.session_id, m.status.data_dir
    ));

    let mut tick = tokio::time::interval(std::time::Duration::from_millis(120));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = tick.tick() => {
                m.ticks = m.ticks.wrapping_add(1);
                // #9 (fix 2): the tick only animates the busy spinner — an
                // idle tick draws nothing.
                let busy = m.turn_active || m.streaming || m.pending_approval.is_some();
                if busy {
                    m.dirty = true;
                }
            }
            key = key_rx.recv() => {
                match key {
                    None | Some(UiKey::Other) => {}
                    Some(k) => {
                        let quit = handle_key(k, &mut m, &input_tx, &approvals, &cancel).await;
                        if quit {
                            return Ok(());
                        }
                        // Any key that reached here may have changed the
                        // input line, scroll, or palette — redraw.
                        m.dirty = true;
                    }
                }
            }
            ev = events.recv() => {
                match ev {
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        m.info(format!("[transcript dropped {n} events — see events.jsonl]"));
                        m.dirty = true;
                    }
                    Err(_) => return Ok(()), // session gone
                    Ok(event) => {
                        if apply_event(&mut m, event) {
                            return Ok(());
                        }
                        m.dirty = true;
                    }
                }
            }
        }
        // #9 (fix 2): draw only when something actually changed.
        if m.dirty {
            terminal
                .draw(|f| ui(f, &mut m))
                .map_err(|e| astrid_core::Error::Io(std::io::Error::other(e)))?;
            m.dirty = false;
        }
    }
}

/// Apply an event to the model. Returns true when the session has ended.
fn apply_event(m: &mut Model, ev: Event) -> bool {
    match ev {
        Event::SessionStarted { session_id, .. } => {
            m.info(format!("session started: {session_id}"));
            false
        }
        Event::SessionEnded { .. } => {
            m.flush_stream();
            true
        }
        Event::TurnStarted { input_preview, .. } => {
            m.flush_stream();
            m.turn_active = true;
            m.turns_seen = true;
            m.follow_tail = true;
            m.push(ratatui::text::Line::styled(
                format!("you ▸ {input_preview}"),
                m.pal.bold(m.pal.user),
            ));
            false
        }
        Event::MessageDelta { text, .. } => {
            m.stream_append(&text);
            false
        }
        Event::ThinkingDelta { text, .. } => {
            m.thinking_buf.push_str(&text);
            false
        }
        Event::NarrationLine { kind, text, .. } => {
            m.narrate(kind, &text);
            false
        }
        Event::ToolStarted { receipt } => {
            m.tool_calls_total += 1;
            let c = m.pal.tool_color(&receipt.tool);
            let mut spans = Vec::new();
            spans.push(ratatui::text::Span::styled("▸ ", m.pal.bold(c)));
            spans.push(ratatui::text::Span::styled(receipt.tool.clone(), m.pal.bold(c)));
            spans.push(ratatui::text::Span::styled(
                format!(" ·{}· ", receipt.risk.as_str()),
                m.pal.dim(),
            ));
            spans.push(ratatui::text::Span::styled(
                truncate(&receipt.args_json, 140),
                m.pal.dim(),
            ));
            m.push(ratatui::text::Line::from(spans));
            false
        }
        Event::ToolCompleted { tool, result_preview, duration_ms, .. } => {
            let c = m.pal.tool_color(&tool);
            let mut spans = Vec::new();
            spans.push(ratatui::text::Span::styled("◂ ", m.pal.bold(m.pal.ok)));
            spans.push(ratatui::text::Span::styled(
                format!("ok {duration_ms}ms "),
                m.pal.fg(m.pal.ok),
            ));
            spans.push(ratatui::text::Span::styled(tool.clone(), m.pal.bold(c)));
            spans.push(ratatui::text::Span::styled(
                format!(" — {}", truncate(&result_preview, 160)),
                m.pal.dim(),
            ));
            m.push(ratatui::text::Line::from(spans));
            false
        }
        Event::ToolFailed { tool, error, duration_ms, .. } => {
            m.push(ratatui::text::Line::styled(
                format!("✗ {tool} failed {duration_ms}ms — {}", truncate(&error, 160)),
                m.pal.fg(m.pal.fail),
            ));
            false
        }
        Event::ToolRefused { tool, reason, .. } => {
            m.push(ratatui::text::Line::styled(
                format!("⊘ {tool} refused — {reason}"),
                m.pal.bold(m.pal.refused),
            ));
            false
        }
        Event::ApprovalRequested { tool, details, .. } => {
            m.pending_approval = Some((tool.clone(), details.clone()));
            m.push(ratatui::text::Line::styled(
                format!("? approval needed: {tool} — y approve · n/esc deny"),
                m.pal.bold(m.pal.approval),
            ));
            false
        }
        Event::ApprovalResolved { approved, .. } => {
            m.pending_approval = None;
            m.info(format!(
                "approval {}",
                if approved { "granted ✓" } else { "denied ⊘" }
            ));
            false
        }
        Event::HookFired { event, script, decision } => {
            m.info(format!("hook {event} {script} → {decision}"));
            false
        }
        Event::TurnCompleted { outcome, provider, ladder_slid, model_calls, .. } => {
            m.turn_active = false;
            m.flush_stream();
            m.last_outcome = Some(outcome_label(&outcome));
            m.model_calls_total += model_calls;
            let slide = if ladder_slid > 0 {
                format!(" · ladder slid {ladder_slid}")
            } else {
                String::new()
            };
            m.info(format!(
                "── {} · {provider}{slide} · {model_calls} model calls ──",
                outcome_label(&outcome)
            ));
            false
        }
    }
}

fn outcome_label(o: &TurnOutcome) -> String {
    match o {
        TurnOutcome::Completed => "completed".into(),
        TurnOutcome::CompletedFastPath => "completed (fast path)".into(),
        TurnOutcome::Cancelled => "cancelled".into(),
        TurnOutcome::Failed(r) => format!("failed: {r}"),
        TurnOutcome::Unverified => "unverified".into(),
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    }
}

/// Handle one key. Returns true when the app should quit.
async fn handle_key(
    k: UiKey,
    m: &mut Model,
    input_tx: &mpsc::Sender<String>,
    approvals: &Arc<ApprovalBridge>,
    cancel: &Arc<AtomicBool>,
) -> bool {
    match k {
        UiKey::CtrlC => {
            if m.pending_approval.is_some() {
                approvals.respond(false);
                return false;
            }
            if m.turn_active {
                cancel.store(true, Ordering::SeqCst);
                m.narrate(astrid_core::NarrationKind::Progress, "cancel requested…");
                return false;
            }
            if m.input.is_empty() {
                return true;
            }
            m.input.clear();
            false
        }
        UiKey::Esc => {
            if m.pending_approval.is_some() {
                approvals.respond(false);
            } else {
                m.input.clear();
            }
            false
        }
        UiKey::PageUp => {
            m.follow_tail = false;
            m.scroll = m.scroll.saturating_sub(10);
            false
        }
        UiKey::PageDown => {
            m.scroll = m.scroll.saturating_add(10);
            false
        }
        UiKey::End => {
            m.follow_tail = true;
            false
        }
        UiKey::Backspace => {
            m.input.pop();
            false
        }
        UiKey::Enter => {
            let text = m.input.trim().to_string();
            if text.is_empty() {
                return false;
            }
            m.input.clear();
            // TUI-local commands never reach the session.
            if let Some(rest) = text.strip_prefix("/theme") {
                let arg = rest.trim();
                if arg.is_empty() {
                    m.info(format!(
                        "themes: {} (usage: /theme <name>)",
                        theme::THEMES.join(", ")
                    ));
                } else {
                    m.pal = theme::by_name(arg);
                    m.info(format!("theme switched to {}", m.pal.name));
                }
                return false;
            }
            if text == "/clear" {
                m.lines.clear();
                m.info("transcript cleared (receipts kept in events.jsonl)");
                return false;
            }
            let _ = input_tx.send(text).await;
            false
        }
        UiKey::Char(c) => {
            // single-key answers while an approval is pending
            if m.pending_approval.is_some() && (c == 'y' || c == 'n') {
                approvals.respond(c == 'y');
                return false;
            }
            // Welcome-pane starters: press 1-3 to fill the input, then Enter
            // to send. Only before the first turn and only into an empty
            // input, so ordinary typing is never hijacked.
            if !m.turns_seen && m.input.is_empty() {
                if let Some(idx) = c
                    .to_digit(10)
                    .map(|d| d as usize)
                    .filter(|d| *d >= 1 && *d <= STARTERS.len())
                {
                    m.input = STARTERS[idx - 1].to_string();
                    return false;
                }
            }
            m.input.push(c);
            false
        }
        UiKey::Other => false,
    }
}

/// Blocking crossterm reader on a dedicated thread, forwarded over tokio.
fn spawn_input_thread(key_tx: mpsc::Sender<UiKey>) {
    std::thread::spawn(move || {
        use crossterm::event::{self, Event as TermEvent, KeyCode, KeyModifiers};
        loop {
            match event::read() {
                Ok(TermEvent::Key(k)) => {
                    let key = match (k.code, k.modifiers) {
                        (KeyCode::Char('c'), m) if m.contains(KeyModifiers::CONTROL) => UiKey::CtrlC,
                        (KeyCode::Char('y'), m) if m.contains(KeyModifiers::CONTROL) => UiKey::Other,
                        (KeyCode::Char(c), _) => UiKey::Char(c),
                        (KeyCode::Enter, _) => UiKey::Enter,
                        (KeyCode::Backspace, _) => UiKey::Backspace,
                        (KeyCode::Esc, _) => UiKey::Esc,
                        (KeyCode::PageUp, _) => UiKey::PageUp,
                        (KeyCode::PageDown, _) => UiKey::PageDown,
                        (KeyCode::End, _) => UiKey::End,
                        _ => UiKey::Other,
                    };
                    if key_tx.blocking_send(key).is_err() {
                        return; // app loop gone
                    }
                }
                Ok(_) => {}
                Err(_) => return,
            }
        }
    });
}

/// The dynamic tail of the transcript: reasoning indicator + live stream.
/// The welcome pane: an agent reporting for duty with the LIVE runtime
/// facts (issue #3) — provider ladder, backend, memory, tools, skills,
/// approval profile — plus starter prompts. Every line is built from
/// `TuiStatus`, so it can never drift into marketing copy; the palette is
/// whatever `/theme` currently selects, so a switch updates it live.
fn hero_lines(m: &Model) -> Vec<ratatui::text::Line<'static>> {
    use ratatui::style::{Modifier, Style};
    use ratatui::text::{Line, Span};
    let s = &m.status;
    let backend = s.managed_by.clone().unwrap_or_else(|| "native".to_string());
    let greeting = SmallTalkPicker::new().reply(
        "hello",
        &SmallTalkFacts {
            agent_name: &s.agent_name,
            provider_desc: &s.provider_desc,
            memory_pages: s.memory_pages,
            hour: chrono::Local::now().format("%H").to_string().parse().ok(),
        },
    );
    let mut out = Vec::new();
    out.push(Line::from(vec![
        Span::styled("◆ ", Style::default().fg(m.pal.accent)),
        Span::styled(
            format!("{} READY FOR WORK", s.agent_name.to_uppercase()),
            Style::default()
                .fg(m.pal.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("  ◇ awaiting task", m.pal.dim()),
    ]));
    out.push(Line::styled(greeting, m.pal.fg(m.pal.assistant)));
    out.push(Line::styled("", m.pal.dim()));
    out.push(Line::styled(
        "── runtime, live ──",
        Style::default().fg(m.pal.accent).add_modifier(Modifier::BOLD),
    ));
    for (label, value) in [
        ("provider ", s.provider_desc.clone()),
        ("backend  ", backend),
        ("memory   ", format!("{} pages", s.memory_pages)),
        ("tools    ", format!("{} registered", s.tool_names.len())),
        ("skills   ", format!("{} bundled", s.skill_count)),
        ("profile  ", s.profile.clone()),
    ] {
        out.push(Line::from(vec![
            Span::styled(label, m.pal.dim()),
            Span::styled(value, m.pal.fg(m.pal.info)),
        ]));
    }
    out.push(Line::styled("", m.pal.dim()));
    out.push(Line::styled(
        "── starters (press 1-3 to fill) ──",
        Style::default().fg(m.pal.accent).add_modifier(Modifier::BOLD),
    ));
    for (i, starter) in STARTERS.iter().enumerate() {
        out.push(Line::from(vec![
            Span::styled(
                format!("{} ", i + 1),
                Style::default().fg(m.pal.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(*starter, m.pal.fg(m.pal.user)),
        ]));
    }
    out.push(Line::styled("", m.pal.dim()));
    out.push(Line::from(vec![
        Span::styled("quick actions  ", m.pal.dim()),
        Span::styled(
            "/memory /tools /skills /help · /theme switches palette live",
            m.pal.fg(m.pal.info),
        ),
    ]));
    out
}

fn display_lines(m: &Model) -> Vec<ratatui::text::Line<'static>> {
    let mut out = m.lines.clone();
    if !m.thinking_buf.is_empty() {
        let head = truncate(&m.thinking_buf, 400);
        out.push(ratatui::text::Line::styled(
            format!("◌ thinking… {head}"),
            m.pal.italic(m.pal.dim),
        ));
    }
    if m.streaming || !m.stream_buf.is_empty() {
        out.push(ratatui::text::Line::styled(
            format!("▍{}", m.stream_buf),
            m.pal.italic(m.pal.assistant),
        ));
    }
    out
}

/// Rough wrapped height of the transcript at the given pane width. Ratatui
/// wraps on word boundaries; ceil(width/pane) is close enough for smooth
/// tail-following.
fn wrapped_height(lines: &[ratatui::text::Line], width: u16) -> usize {
    if width == 0 {
        return lines.len();
    }
    let w = width as usize;
    lines
        .iter()
        .map(|l| l.width().div_ceil(w).max(1))
        .sum()
}

fn ui(f: &mut ratatui::Frame, m: &mut Model) {
    use ratatui::layout::{Constraint, Layout};
    use ratatui::style::{Modifier, Style};
    use ratatui::text::{Line, Span, Text};
    use ratatui::widgets::{Block, Borders, Paragraph};

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .split(f.area());
    let cols = Layout::horizontal([Constraint::Percentage(68), Constraint::Percentage(32)])
        .split(rows[1]);

    // ---- header bar ----
    let busy = m.turn_active || m.streaming || m.pending_approval.is_some();
    let spinner = if busy {
        SPINNER[m.ticks % SPINNER.len()]
    } else {
        "◇"
    };
    let header = Line::from(vec![
        Span::styled("◆ ", Style::default().fg(m.pal.accent)),
        Span::styled("ASTRID AGENT OS", Style::default().fg(m.pal.accent).add_modifier(Modifier::BOLD)),
        Span::styled("  ·  ", m.pal.dim()),
        Span::styled(format!("theme {}", m.pal.name), m.pal.italic(m.pal.accent)),
        Span::styled("  ·  ", m.pal.dim()),
        Span::styled(truncate(&m.status.provider_desc, 52), m.pal.fg(m.pal.info)),
        Span::styled("  ·  ", m.pal.dim()),
        Span::styled(
            format!("{spinner} {}", m.status.agent_name),
            m.pal.italic(m.pal.info),
        ),
    ]);
    f.render_widget(Paragraph::new(header), rows[0]);

    // ---- transcript (tail-following) ----
    // Before the first turn: the welcome pane — an agent reporting for
    // duty with its own live facts (never marketing copy), themed, and
    // replaced by the transcript as soon as work starts.
    let pane_w = cols[0].width.saturating_sub(2);
    let pane_h = cols[0].height.saturating_sub(2) as usize;
    // #9 (fixes 1+3): viewport-slice rendering. Before the first turn the
    // pane is a handful of hero lines — the small path is fine there.
    let (window, skip_inside) = if m.turns_seen {
        let (w, skip, _total) = m.transcript_window(pane_w, pane_h);
        (w, skip)
    } else {
        // The welcome pane is a handful of lines; keep the original
        // full-content scroll math there (identical visual behavior).
        let mut hero = hero_lines(m);
        hero.extend(display_lines(m));
        let total_h = wrapped_height(&hero, pane_w);
        let max_scroll = total_h.saturating_sub(pane_h);
        if m.follow_tail || m.scroll >= max_scroll {
            m.follow_tail = true;
            m.scroll = max_scroll;
        }
        (hero, m.scroll)
    };
    let title = if m.follow_tail {
        " transcript — live (pgup to scroll) "
    } else {
        " transcript — scrolled (pgdn/end to follow) "
    };
    let transcript = Paragraph::new(Text::from(window))
        .block(
            Block::new()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(m.pal.border))
                .title(Span::styled(title, Style::default().fg(m.pal.border_focus))),
        )
        .wrap(ratatui::widgets::Wrap { trim: false })
        .scroll((skip_inside as u16, 0));
    f.render_widget(transcript, cols[0]);

    // ---- right rail ----
    let rail = m.rail_lines();
    let rail_view = Paragraph::new(Text::from(rail))
        .block(
            Block::new()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(m.pal.border))
                .title(Span::styled(" status ", Style::default().fg(m.pal.accent))),
        )
        .wrap(ratatui::widgets::Wrap { trim: false });
    f.render_widget(rail_view, cols[1]);

    // ---- input box ----
    let (input_title, border_color) = if m.pending_approval.is_some() {
        (" APPROVAL PENDING — y approve · n/esc deny ", m.pal.approval)
    } else if m.turn_active {
        (" input — ctrl+c cancels the turn ", m.pal.border_focus)
    } else {
        (" input — enter sends · ctrl+c quits when idle ", m.pal.border)
    };
    let body = if m.input.is_empty() && m.pending_approval.is_none() && !m.turn_active {
        Span::styled("› ask anything — /help for commands", m.pal.dim())
    } else {
        Span::styled(format!("› {}", m.input), m.pal.fg(m.pal.assistant))
    };
    let input = Paragraph::new(Line::from(body)).block(
        Block::new()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color))
            .title(Span::styled(
                input_title,
                Style::default().fg(border_color),
            )),
    );
    f.render_widget(input, rows[2]);

    // ---- status bar ----
    let spinner_span = |m: &Model, color| {
        Span::styled(
            format!(" {} ", SPINNER[m.ticks % SPINNER.len()]),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )
    };
    let state_span = if m.pending_approval.is_some() {
        Line::from(vec![
            spinner_span(m, m.pal.status_approval),
            Span::styled(
                "APPROVAL ",
                Style::default()
                    .fg(m.pal.status_approval)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else if m.streaming {
        Line::from(vec![
            spinner_span(m, m.pal.status_stream),
            Span::styled(
                "STREAMING ",
                Style::default()
                    .fg(m.pal.status_stream)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else if m.turn_active {
        Line::from(vec![
            spinner_span(m, m.pal.status_work),
            Span::styled(
                "WORKING ",
                Style::default()
                    .fg(m.pal.status_work)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else {
        Line::from(Span::styled(
            " READY ",
            Style::default()
                .fg(m.pal.status_ready)
                .add_modifier(Modifier::BOLD),
        ))
    };
    let mut bar_spans = state_span.spans;
    if let Some(owner) = &m.status.managed_by {
        bar_spans.push(Span::styled(
            format!("{} ", owner.to_uppercase()),
            Style::default()
                .fg(m.pal.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }
    bar_spans.push(Span::styled(
        format!(
            "{} model calls · {} tool calls · {} tools",
            m.model_calls_total,
            m.tool_calls_total,
            m.status.tool_names.len(),
        ),
        m.pal.fg(m.pal.info),
    ));
    f.render_widget(Paragraph::new(Line::from(bar_spans)), rows[3]);
}

/// Group tool names into display families, in stable registry order.
fn grouped_tools(names: &[String]) -> Vec<(&'static str, Vec<String>)> {
    let mut fs: Vec<String> = Vec::new();
    let mut shell: Vec<String> = Vec::new();
    let mut mem: Vec<String> = Vec::new();
    let mut skills: Vec<String> = Vec::new();
    let mut web: Vec<String> = Vec::new();
    let mut agent: Vec<String> = Vec::new();
    let mut meta: Vec<String> = Vec::new();
    let mut mcp: Vec<String> = Vec::new();
    let mut plugin: Vec<String> = Vec::new();
    let mut openhands: Vec<String> = Vec::new();
    for n in names {
        if n.starts_with("fs_") {
            fs.push(n.clone());
        } else if n.starts_with("shell_") {
            shell.push(n.clone());
        } else if n.starts_with("mem_") {
            mem.push(n.clone());
        } else if n.starts_with("skills_") {
            skills.push(n.clone());
        } else if n.starts_with("web_") {
            web.push(n.clone());
        } else if n.starts_with("agent_") {
            agent.push(n.clone());
        } else if n.starts_with("mcp_") {
            mcp.push(n.clone());
        } else if n.starts_with("plugin_") {
            plugin.push(n.clone());
        } else if n.ends_with("Tool") {
            // OpenHands tool class names (TerminalTool, FileEditorTool, ...).
            openhands.push(n.clone());
        } else {
            meta.push(n.clone());
        }
    }
    let mut out: Vec<(&'static str, Vec<String>)> = Vec::new();
    for (label, group) in [
        ("fs", fs),
        ("shell", shell),
        ("memory", mem),
        ("skills", skills),
        ("web", web),
        ("workforce", agent),
        ("mcp", mcp),
        ("plugins", plugin),
        ("openhands", openhands),
        ("meta", meta),
    ] {
        if !group.is_empty() {
            out.push((label, group));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::text::Line;

    fn model() -> Model {
        Model::new(TuiStatus {
            agent_name: "Astrid".into(),
            session_id: "sess_test".into(),
            provider_desc: "offline".into(),
            profile: "auto".into(),
            tool_names: vec!["fs_read".into()],
            skill_count: 0,
            agent_count: 0,
            memory_pages: 0,
            data_dir: ".".into(),
            hook_count: 0,
            theme: "midnight".into(),
            ladder_summary: vec![],
            mcp_lines: vec![],
            plugin_count: 0,
            managed_by: None,
        })
    }

    fn line_text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.to_string()).collect()
    }

    #[test]
    fn welcome_pane_carries_the_live_runtime_facts() {
        // #3: the hero is built from TuiStatus only — no hardcoded facts
        // that could drift, no raw placeholders, all six facts present.
        let mut m = model();
        m.status.provider_desc = "kilo-auto/free, then the offline agent".into();
        m.status.memory_pages = 7;
        m.status.tool_names = (0..28).map(|i| format!("tool_{i}")).collect();
        m.status.skill_count = 8;
        let hero = hero_lines(&m);
        let joined = hero
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("ASTRID READY FOR WORK"), "{joined}");
        assert!(joined.contains("kilo-auto/free, then the offline agent"));
        assert!(joined.contains("native"), "backend line: {joined}");
        assert!(joined.contains("7 pages"));
        assert!(joined.contains("28 registered"));
        assert!(joined.contains("8 bundled"));
        assert!(joined.contains("auto"), "profile: {joined}");
        for s in STARTERS {
            assert!(joined.contains(s), "starter `{s}` missing: {joined}");
        }
        assert!(
            !joined.contains('{') && !joined.contains('}'),
            "no raw placeholders: {joined}"
        );
        assert!(!m.turns_seen, "the hero shows before the first turn");
    }

    #[tokio::test]
    async fn starter_keys_fill_the_input_only_before_the_first_turn() {
        // #3: press 1-3 to fill a starter; once a turn has started the digit
        // is ordinary typing again.
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let approvals = Arc::new(crate::ApprovalBridge::new());
        let cancel = Arc::new(AtomicBool::new(false));
        let mut m = model();
        assert!(!m.turns_seen);
        handle_key(UiKey::Char('1'), &mut m, &tx, &approvals, &cancel).await;
        assert_eq!(m.input, STARTERS[0], "digit 1 fills the first starter");
        handle_key(UiKey::Esc, &mut m, &tx, &approvals, &cancel).await; // clears
        assert!(m.input.is_empty());
        m.turns_seen = true;
        handle_key(UiKey::Char('1'), &mut m, &tx, &approvals, &cancel).await;
        assert_eq!(m.input, "1", "after the first turn, digits are typing");
        // Empty input but no hero: digits also type normally mid-session.
        m.input.clear();
        m.turns_seen = true;
        handle_key(UiKey::Char('2'), &mut m, &tx, &approvals, &cancel).await;
        assert_eq!(m.input, "2");
    }

    #[test]
    fn streaming_then_flush_replaces_raw_lines_with_clean_block() {
        let mut m = model();
        m.push(Line::styled("you ▸ search the web", ratatui::style::Style::default()));
        m.stream_append("Here's what I found for **rust**:\n\n- **Rust** — a language\n  https://en.wikipedia.org/?curid=29414838\n\nSource: web");
        // raw lines pushed mid-stream: 2 completed lines + live buffer
        assert!(m.lines.len() > 1, "raw newline splits push lines");
        m.flush_stream();
        let texts: Vec<String> = m.lines.iter().map(|l| line_text(l)).collect();
        let joined = texts.join("\n");
        // the raw dump must be gone; the clean block must be present
        assert!(texts.iter().any(|t| t.contains("▌ astrid")), "header: {joined}");
        assert!(joined.contains("• **Rust**") || joined.contains("• Rust"), "bullet: {joined}");
        assert!(joined.contains("https://en.wikipedia.org/?curid=29414838"), "link: {joined}");
        // no duplication of the streamed text
        assert_eq!(joined.matches("a language").count(), 1, "dedup: {joined}");
        assert!(m.answer_start == usize::MAX && m.answer_raw.is_empty());
    }

    #[test]
    fn answer_block_styles_bullets_headings_and_code() {
        let m = model();
        let block = m.render_answer_block(
            "# Summary\n\nTop line with **bold** and `code`.\n\n- first bullet\n- second bullet\n\n```\ncode line\n```\n\n> quoted",
        );
        let texts: Vec<String> = block.iter().map(|l| line_text(l)).collect();
        let joined = texts.join("\n");
        assert!(joined.contains("▌ Summary"), "heading: {joined}");
        assert!(joined.contains("• first bullet"), "bullet: {joined}");
        assert!(joined.contains("• second bullet"), "bullet: {joined}");
        assert!(joined.contains("│ code line"), "code: {joined}");
        assert!(joined.contains("❝ quoted"), "quote: {joined}");
        assert!(!joined.contains("**bold**"), "bold markers must be consumed: {joined}");
        assert!(!joined.contains("`code`"), "code ticks consumed: {joined}");
        // spans actually styled: bold span exists
        let bold_spans = block.iter().flat_map(|l| l.spans.iter())
            .any(|s| s.style.add_modifier.contains(ratatui::style::Modifier::BOLD) && s.content == "bold");
        assert!(bold_spans, "inline bold span styled");
    }

    #[test]
    fn inline_spans_split_bold_code_and_urls() {
        let spans = inline_spans(
            "see **this** and `that` at https://example.com/x now",
            ratatui::style::Style::default(),
            ratatui::style::Style::default(),
            ratatui::style::Style::default(),
            ratatui::style::Style::default(),
        );
        let contents: Vec<&str> = spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(contents.contains(&"this"), "{contents:?}");
        assert!(contents.contains(&"that"), "{contents:?}");
        assert!(contents.contains(&"https://example.com/x"), "{contents:?}");
        assert!(contents.contains(&"see "), "{contents:?}");
        assert!(contents.contains(&" and  now") || contents.iter().any(|c| c.contains(" now")), "{contents:?}");
        // no raw markdown markers survive
        assert!(!contents.iter().any(|c| c.contains("**")), "{contents:?}");
        assert!(!contents.iter().any(|c| c.contains('`')), "{contents:?}");
    }

    #[test]
    fn managed_backend_is_visible_in_rail_and_status_bar() {
        let mut m = model();
        m.status.managed_by = Some("OpenHands".to_string());
        m.status.provider_desc = "openhands @ http://127.0.0.1:61002".to_string();
        m.status.mcp_lines = vec!["OpenHands (agent.mcp_config)".to_string()];
        m.status.tool_names = vec!["TerminalTool".to_string()];
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
        term.draw(|f| ui(f, &mut m)).unwrap();
        let text: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("backend OpenHands"), "{text}");
        assert!(text.contains("OPENHANDS"), "{text}");
        assert!(text.contains("OpenHands (agent.mcp_config)"), "{text}");
    }
}

#[cfg(test)]
mod bench_ui {
    use super::*;

    /// A model carrying a realistic long transcript: N transcript lines of
    /// mixed content (plain, styled markdown-ish, tool receipts).
    fn big_model(n: usize) -> Model {
        let status = TuiStatus {
            agent_name: "Astrid".into(),
            session_id: "sess_bench".into(),
            provider_desc: "offline".into(),
            profile: "auto".into(),
            tool_names: vec!["fs_read".into(), "shell_run".into(), "mem_remember".into()],
            skill_count: 8,
            agent_count: 12,
            memory_pages: 40,
            data_dir: ".".into(),
            hook_count: 0,
            theme: "midnight".into(),
            ladder_summary: vec!["kilo-auto/free @ x: configured".into()],
            mcp_lines: vec![],
            plugin_count: 0,
            managed_by: None,
        };
        let mut m = Model::new(status);
        m.turns_seen = true;
        for i in 0..n {
            match i % 3 {
                0 => m.push(ratatui::text::Line::styled(
                    format!("line {i} — plain text of a transcript answer"),
                    m.pal.fg(m.pal.assistant),
                )),
                1 => m.push(ratatui::text::Line::styled(
                    format!("line {i} — **styled** with `spans` and formatting"),
                    m.pal.italic(m.pal.info),
                )),
                _ => m.push(ratatui::text::Line::styled(
                    format!("▸ shell_run ·high· {{\"command\": \"echo {i}\"}}"),
                    m.pal.bold(m.pal.accent),
                )),
            }
        }
        m
    }

    /// #9 baseline: the per-frame content build (display_lines + wrapped
    /// height) at the tick rate, idle vs streaming, across transcript sizes.
    #[test]
    fn bench_frame_content_build() {
        let pane_w = 78u16; // 68% of a 120-col terminal minus borders
        for (n, label) in [(500, "500"), (5_000, "5k")] {
            let m = big_model(n);
            // warm caches (regex OnceLock etc.)
            let _ = display_lines(&m);
            let t0 = std::time::Instant::now();
            let iters = 200;
            let mut total_h = 0usize;
            for _ in 0..iters {
                let content = display_lines(&m);
                total_h = total_h.wrapping_add(wrapped_height(&content, pane_w));
            }
            let per_frame = t0.elapsed().as_micros() as f64 / iters as f64;
            // idle tick budget at 120 ms = 8.3 frames/s: a frame's content
            // build alone must not eat a visible chunk of it.
            println!(
                "PERF {label:>4} lines: content build {per_frame:8.1} µs/frame ({total_h} wrapped)",
            );
        }
    }

    /// #9 baseline: a full ui() draw with the TestBackend at 5k lines —
    /// includes layout + both panes + rail.
    #[test]
    fn bench_full_ui_draw() {
        use ratatui::backend::TestBackend;
        let mut m = big_model(5_000);
        let mut term = ratatui::Terminal::new(TestBackend::new(120, 40)).unwrap();
        term.draw(|f| ui(f, &mut m)).unwrap(); // warm
        let t0 = std::time::Instant::now();
        let iters = 100;
        for _ in 0..iters {
            term.draw(|f| ui(f, &mut m)).unwrap();
        }
        let per_frame = t0.elapsed().as_micros() as f64 / iters as f64;
        println!("PERF full ui() draw (5k lines): {per_frame:8.1} µs/frame");
    }

    /// #9 baseline: how much of that frame is the deep clone of the whole
    /// transcript (display_lines starts with m.lines.clone()).
    #[test]
    fn bench_lines_clone_share() {
        let m = big_model(5_000);
        let t0 = std::time::Instant::now();
        let iters = 200;
        for _ in 0..iters {
            let _ = m.lines.clone();
        }
        let per = t0.elapsed().as_micros() as f64 / iters as f64;
        println!("PERF 5k lines: bare Vec<Line> deep clone {per:8.1} µs");
    }

    /// #9 after: the viewport-window build (transcript_window) at 5k lines
    /// — the path that replaced the whole-transcript content build.
    #[test]
    fn bench_transcript_window() {
        let mut m = big_model(5_000);
        let _ = m.transcript_window(78, 38); // warm the prefix cache
        let t0 = std::time::Instant::now();
        let iters = 1_000;
        for _ in 0..iters {
            let _ = m.transcript_window(78, 38);
        }
        let per = t0.elapsed().as_micros() as f64 / iters as f64;
        println!("PERF 5k lines: transcript_window (viewport build) {per:8.1} µs/frame");
    }

    /// #9 after: streaming-frame cost — the window rebuilds every delta
    /// (stream_buf changes each frame), so measure with a mutating tail.
    #[test]
    fn bench_streaming_frame_window() {
        let mut m = big_model(5_000);
        m.streaming = true;
        let _ = m.transcript_window(78, 38);
        let t0 = std::time::Instant::now();
        let iters = 1_000;
        for i in 0..iters {
            m.stream_buf = format!("token {i} of a streaming answer that grows");
            let _ = m.transcript_window(78, 38);
        }
        let per = t0.elapsed().as_micros() as f64 / iters as f64;
        println!("PERF 5k lines: streaming-frame window build {per:8.1} µs/frame");
    }
}

#[cfg(test)]
mod visual_regression {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::widgets::{Block, Borders, Paragraph};

    /// A model with distinguishable lines: L0..L4999 plus live buffers.
    fn model_n(n: usize, streaming: bool, thinking: bool) -> Model {
        let status = TuiStatus {
            agent_name: "Astrid".into(),
            session_id: "sess_vr".into(),
            provider_desc: "offline".into(),
            profile: "auto".into(),
            tool_names: vec!["fs_read".into()],
            skill_count: 1,
            agent_count: 1,
            memory_pages: 2,
            data_dir: ".".into(),
            hook_count: 0,
            theme: "midnight".into(),
            ladder_summary: vec![],
            mcp_lines: vec![],
            plugin_count: 0,
            managed_by: None,
        };
        let mut m = Model::new(status);
        m.turns_seen = true;
        for i in 0..n {
            m.push(ratatui::text::Line::styled(
                format!("L{i} the {i}th transcript line with text"),
                m.pal.fg(m.pal.assistant),
            ));
        }
        if streaming {
            m.streaming = true;
            m.stream_buf = "▍streaming tail text".into();
        }
        if thinking {
            m.thinking_buf = "considering the answer carefully".into();
        }
        m
    }

    /// The LEGACY transcript render (pre-#9): full content clone, full
    /// wrap accounting, Paragraph scrolled from the top. Kept verbatim
    /// from the old ui() so the visual regression is exact.
    fn legacy_draw(
        m: &mut Model,
        w: u16,
        h: u16,
    ) -> ratatui::buffer::Buffer {
        let mut term = ratatui::Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let rows = ratatui::layout::Layout::vertical([
                ratatui::layout::Constraint::Length(1),
                ratatui::layout::Constraint::Min(1),
                ratatui::layout::Constraint::Length(3),
                ratatui::layout::Constraint::Length(1),
            ])
            .split(f.area());
            let cols = ratatui::layout::Layout::horizontal([
                ratatui::layout::Constraint::Percentage(68),
                ratatui::layout::Constraint::Percentage(32),
            ])
            .split(rows[1]);
            let content = display_lines(m);
            let pane_w = cols[0].width.saturating_sub(2);
            let pane_h = cols[0].height.saturating_sub(2) as usize;
            let total_h = wrapped_height(&content, pane_w);
            let max_scroll = total_h.saturating_sub(pane_h);
            if m.follow_tail || m.scroll >= max_scroll {
                m.follow_tail = true;
                m.scroll = max_scroll;
            }
            let transcript = Paragraph::new(ratatui::text::Text::from(content))
                .block(Block::new().borders(Borders::ALL))
                .wrap(ratatui::widgets::Wrap { trim: false })
                .scroll((m.scroll as u16, 0));
            f.render_widget(transcript, cols[0]);
        })
        .unwrap();
        let b = term.backend().buffer().clone();
        b
    }

    /// The NEW transcript render (viewport window), same area.
    fn new_draw(m: &mut Model, w: u16, h: u16) -> ratatui::buffer::Buffer {
        let mut term = ratatui::Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let rows = ratatui::layout::Layout::vertical([
                ratatui::layout::Constraint::Length(1),
                ratatui::layout::Constraint::Min(1),
                ratatui::layout::Constraint::Length(3),
                ratatui::layout::Constraint::Length(1),
            ])
            .split(f.area());
            let cols = ratatui::layout::Layout::horizontal([
                ratatui::layout::Constraint::Percentage(68),
                ratatui::layout::Constraint::Percentage(32),
            ])
            .split(rows[1]);
            let pane_w = cols[0].width.saturating_sub(2);
            let pane_h = cols[0].height.saturating_sub(2) as usize;
            let (window, skip_inside, _t) = m.transcript_window(pane_w, pane_h);
            let transcript = Paragraph::new(ratatui::text::Text::from(window))
                .block(Block::new().borders(Borders::ALL))
                .wrap(ratatui::widgets::Wrap { trim: false })
                .scroll((skip_inside as u16, 0));
            f.render_widget(transcript, cols[0]);
        })
        .unwrap();
        term.backend().buffer().clone()
    }

    fn assert_same(label: &str, m: &mut Model, w: u16, h: u16) {
        let mut a = m.clone();
        let legacy = legacy_draw(&mut a, w, h);
        m.scroll = a.scroll;
        m.follow_tail = a.follow_tail;
        let new = new_draw(m, w, h);
        assert_eq!(
            legacy.area(),
            new.area(),
            "{label}: buffer sizes differ"
        );
        for i in 0..legacy.content().len() {
            let l = &legacy.content()[i];
            let n = &new.content()[i];
            assert_eq!(
                l.symbol(),
                n.symbol(),
                "{label}: cell {i} differs (x={}, y={}): {:?} vs {:?}",
                i % new.area().width as usize,
                i / new.area().width as usize,
                l.symbol(),
                n.symbol(),
            );
            assert_eq!(
                (l.fg, l.bg, l.modifier),
                (n.fg, n.bg, n.modifier),
                "{label}: style differs at cell {i}"
            );
        }
    }

    /// #9 visual regression: the viewport-window render is byte-identical
    /// to the legacy full-content render, across scroll states and sizes.
    #[test]
    fn viewport_render_matches_legacy_exactly() {
        assert_same("tail-follow 500", &mut model_n(500, false, false), 120, 40);
        assert_same("tail-follow 5k", &mut model_n(5_000, false, false), 120, 40);
        let mut m = model_n(5_000, false, false);
        m.follow_tail = false;
        m.scroll = 2_300;
        assert_same("scrolled mid-transcript 5k", &mut m, 120, 40);
        let mut m = model_n(5_000, false, false);
        m.follow_tail = false;
        m.scroll = 7;
        assert_same("scrolled near top 5k", &mut m, 120, 40);
        assert_same("streaming tail 5k", &mut model_n(5_000, true, false), 120, 40);
        assert_same("thinking tail 5k", &mut model_n(5_000, false, true), 120, 40);
        assert_same(
            "streaming+thinking 5k",
            &mut model_n(5_000, true, true),
            120,
            40,
        );
        assert_same("narrow terminal 5k", &mut model_n(5_000, true, false), 80, 24);
        assert_same("tiny terminal 5k", &mut model_n(5_000, true, false), 40, 10);
    }
}
