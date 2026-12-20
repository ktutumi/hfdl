mod input;
use crate::classify::{classify, is_default_on_optional, Classification, RepoFile};
use crate::config::{parse_repo_input, predicted_parallelism, Config};
use crate::download::{run_download, DownloadEvent};
use crate::hf_api::{fetch_tree, load_token, make_client};
use crate::plan::{build_plan, Plan};
use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyModifiers};
use futures_util::StreamExt;
use ratatui::Terminal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Screen {
    Input,
    Select,
    Confirm,
    Download,
    Settings,
}

pub enum AppEvent {
    Fetched(Result<(String, String, Classification), String>),
    Download(DownloadEvent),
}

#[derive(Debug, Clone)]
pub enum RowKind {
    Group(usize),
    Optional(RepoFile),
}

#[derive(Debug, Clone)]
pub struct SelectRow {
    pub label: String,
    pub size: u64,
    pub files: usize,
    pub kind: RowKind,
    pub checked: bool,
    pub section: &'static str,
}

#[derive(Debug, Clone, Default)]
pub struct FileProgress {
    pub downloaded: u64,
    pub total: u64,
    pub status: String,
    pub done: bool,
    pub skipped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DownloadState {
    Running {
        started: Instant,
    },
    Finished {
        downloaded_files: usize,
        skipped_files: usize,
    },
    Failed(String),
    Cancelled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Classification,
    Size,
    Name,
}

impl SortOrder {
    fn next(self) -> Self {
        match self {
            Self::Classification => Self::Size,
            Self::Size => Self::Name,
            Self::Name => Self::Classification,
        }
    }
}

#[derive(Default)]
pub struct Scroll {
    pub offset: usize,
    pub height: u16,
}

impl Scroll {
    fn navigate(&mut self, key: KeyCode) {
        let page = self.height.saturating_sub(1).max(1) as usize;
        self.offset = match key {
            KeyCode::Home => 0,
            KeyCode::End => usize::MAX,
            KeyCode::Up => self.offset.saturating_sub(1),
            KeyCode::Down => self.offset.saturating_add(1),
            KeyCode::PageUp => self.offset.saturating_sub(page),
            KeyCode::PageDown => self.offset.saturating_add(page),
            _ => self.offset,
        };
    }
}

pub struct App {
    pub config: Config,
    pub screen: Screen,
    pub should_quit: bool,
    pub status: String,

    // Input screen
    pub repo_input: String,
    pub cursor: usize,
    pub history: Vec<String>,
    history_draft: Option<(String, usize)>,
    pub input_focus: usize, // 0 = repo, 1 = base dir, 2 = pattern
    pub base_dir_index: usize,
    pub pattern_index: usize,
    pub loading: bool,

    // Selection
    pub account: String,
    pub model: String,
    pub classification: Option<Classification>,
    pub rows: Vec<SelectRow>,
    pub row_index: usize,
    pub visible: Vec<usize>,
    pub filter: String,
    pub searching: bool,
    pub sort_order: SortOrder,
    pub free_space: Option<u64>,
    pub preview_scroll: Scroll,
    pub confirm_scroll: Scroll,
    pub download_scroll: Scroll,

    // Confirm / download
    pub plan: Option<Plan>,
    pub progress: Vec<FileProgress>,
    pub download_state: Option<DownloadState>,
    pub bytes_at_start: u64,
    pub log: Vec<String>,
    cancel: Arc<AtomicBool>,

    // Settings
    pub settings_focus: usize,
    pub new_base_dir: String,
    pub delete_base_dir_index: usize,
    pub new_pattern: String,
    pub delete_pattern_index: usize,
    settings_return: Screen,

    tx: mpsc::UnboundedSender<AppEvent>,
    rx: mpsc::UnboundedReceiver<AppEvent>,
}

pub fn fmt_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.2} {}", UNITS[unit])
    }
}

impl App {
    pub fn new(mut config: Config) -> App {
        config.normalize_base_dirs();
        // Per-download selection starts at the saved default.
        let base_dir_index = config.default_base_dir_index();
        let pattern_index = config
            .patterns
            .iter()
            .position(|p| p == &config.default_pattern)
            .unwrap_or(0);
        let (tx, rx) = mpsc::unbounded_channel();
        App {
            config,
            screen: Screen::Input,
            should_quit: false,
            status: String::new(),
            repo_input: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_draft: None,
            input_focus: 0,
            base_dir_index,
            pattern_index,
            loading: false,
            account: String::new(),
            model: String::new(),
            classification: None,
            rows: Vec::new(),
            row_index: 0,
            visible: Vec::new(),
            filter: String::new(),
            searching: false,
            sort_order: SortOrder::Classification,
            free_space: None,
            preview_scroll: Scroll::default(),
            confirm_scroll: Scroll::default(),
            download_scroll: Scroll::default(),
            plan: None,
            progress: Vec::new(),
            download_state: None,
            bytes_at_start: 0,
            log: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            settings_focus: 0,
            new_base_dir: String::new(),
            delete_base_dir_index: 0,
            new_pattern: String::new(),
            delete_pattern_index: 0,
            settings_return: Screen::Input,
            tx,
            rx,
        }
    }

    pub fn current_base_dir(&self) -> String {
        self.config
            .base_dirs
            .get(self.base_dir_index)
            .cloned()
            .unwrap_or_else(|| self.config.default_base_dir.clone())
    }

    pub fn current_pattern(&self) -> String {
        self.config
            .patterns
            .get(self.pattern_index)
            .cloned()
            .unwrap_or_else(|| "{account}/{model}".to_string())
    }

    pub fn selected_groups(&self) -> Vec<usize> {
        self.rows
            .iter()
            .filter(|r| r.checked)
            .filter_map(|r| match &r.kind {
                RowKind::Group(i) => Some(*i),
                _ => None,
            })
            .collect()
    }

    pub fn selected_optional(&self) -> Vec<RepoFile> {
        self.rows
            .iter()
            .filter(|r| r.checked)
            .filter_map(|r| match &r.kind {
                RowKind::Optional(f) => Some(f.clone()),
                _ => None,
            })
            .collect()
    }

    /// Preview plan for the selection screen (auto-added files, notices).
    pub fn preview_plan(&self) -> Option<Plan> {
        let classification = self.classification.as_ref()?;
        let groups = self.selected_groups();
        if groups.is_empty() {
            return None;
        }
        Some(build_plan(
            &self.current_base_dir(),
            &self.current_pattern(),
            &self.account,
            &self.model,
            "main",
            classification,
            &groups,
            &self.selected_optional(),
        ))
    }

    fn start_fetch(&mut self) {
        if self.loading {
            return;
        }
        let (account, model) = match parse_repo_input(&self.repo_input) {
            Ok(v) => v,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        self.loading = true;
        self.status = format!("{account}/{model} のファイル一覧を取得中...");
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let repo = format!("{account}/{model}");
            let result = async {
                let client = make_client()?;
                let token = load_token();
                let files = fetch_tree(&client, &repo, "main", token.as_deref()).await?;
                if files.is_empty() {
                    return Err("ファイルが見つかりませんでした".to_string());
                }
                Ok((account, model, classify(&repo, &files)))
            }
            .await;
            let _ = tx.send(AppEvent::Fetched(result));
        });
    }

    fn on_fetched(&mut self, result: Result<(String, String, Classification), String>) {
        self.loading = false;
        match result {
            Ok((account, model, classification)) => {
                self.account = account;
                self.model = model;
                self.rows = build_rows(&classification);
                self.filter.clear();
                self.searching = false;
                self.sort_order = SortOrder::Classification;
                self.refresh_rows();
                self.check_space();
                self.preview_scroll.offset = 0;
                self.classification = Some(classification);
                self.status = String::new();
                self.screen = Screen::Select;
            }
            Err(e) => {
                self.status = e;
            }
        }
    }

    fn start_download(&mut self) {
        let Some(plan) = self.plan.clone() else {
            return;
        };
        self.download_scroll.offset = 0;
        self.progress = plan
            .entries
            .iter()
            .map(|e| FileProgress {
                downloaded: 0,
                total: e.source.size,
                status: "待機中".to_string(),
                ..Default::default()
            })
            .collect();
        self.download_state = Some(DownloadState::Running {
            started: Instant::now(),
        });
        self.bytes_at_start = 0;
        self.log.clear();
        self.cancel = Arc::new(AtomicBool::new(false));
        self.screen = Screen::Download;

        let (dl_tx, mut dl_rx) = mpsc::unbounded_channel::<DownloadEvent>();
        let app_tx = self.tx.clone();
        tokio::spawn(async move {
            while let Some(ev) = dl_rx.recv().await {
                if app_tx.send(AppEvent::Download(ev)).is_err() {
                    break;
                }
            }
        });

        let repo = format!("{}/{}", self.account, self.model);
        let memory = self.config.memory.clone();
        let verify = self.config.verify_hash;
        let cancel = self.cancel.clone();
        tokio::spawn(async move {
            match make_client() {
                Ok(client) => {
                    run_download(
                        client,
                        repo,
                        "main".to_string(),
                        plan.entries,
                        memory,
                        verify,
                        load_token(),
                        dl_tx.clone(),
                        cancel,
                    )
                    .await;
                }
                Err(e) => {
                    let _ = dl_tx.send(DownloadEvent::Failed(e));
                }
            }
        });
    }

    fn on_download_event(&mut self, ev: DownloadEvent) {
        match ev {
            DownloadEvent::FileProgress {
                index,
                downloaded,
                total,
                status,
            } => {
                if let Some(p) = self.progress.get_mut(index) {
                    if self.bytes_at_start == 0 && downloaded > 0 && p.downloaded == 0 {
                        // First progress may include resumed bytes; speed is
                        // computed from growth after this snapshot in ui.
                    }
                    p.downloaded = downloaded;
                    p.total = total;
                    if !p.done {
                        p.status = status;
                    }
                }
            }
            DownloadEvent::FileDone { index, skipped } => {
                if let Some(p) = self.progress.get_mut(index) {
                    p.done = true;
                    p.skipped = skipped;
                    p.downloaded = p.total;
                    p.status = if skipped {
                        "スキップ".into()
                    } else {
                        "完了".into()
                    };
                }
            }
            DownloadEvent::Log(msg) => {
                self.log.push(msg);
                if self.log.len() > 6 {
                    self.log.remove(0);
                }
            }
            DownloadEvent::Finished {
                downloaded_files,
                skipped_files,
            } => {
                self.download_state = Some(DownloadState::Finished {
                    downloaded_files,
                    skipped_files,
                });
            }
            DownloadEvent::Failed(msg) => {
                if msg.contains("キャンセル") {
                    self.download_state = Some(DownloadState::Cancelled);
                } else {
                    self.download_state = Some(DownloadState::Failed(msg));
                }
            }
            DownloadEvent::Cancelled => {
                self.download_state = Some(DownloadState::Cancelled);
            }
        }
    }

    pub fn total_downloaded(&self) -> u64 {
        self.progress.iter().map(|p| p.downloaded).sum()
    }
    pub fn total_size(&self) -> u64 {
        self.progress.iter().map(|p| p.total).sum()
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.cancel.store(true, Ordering::Relaxed);
            self.should_quit = true;
            return;
        }
        match self.screen {
            Screen::Input => self.key_input(key),
            Screen::Select => self.key_select(key),
            Screen::Confirm => self.key_confirm(key),
            Screen::Download => self.key_download(key),
            Screen::Settings => self.key_settings(key),
        }
    }

    fn key_input(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.should_quit = true,
            KeyCode::F(2) => {
                self.settings_return = Screen::Input;
                self.screen = Screen::Settings;
            }
            KeyCode::Tab => {
                self.input_focus = (self.input_focus + 1) % 3;
            }
            KeyCode::BackTab => {
                self.input_focus = (self.input_focus + 2) % 3;
            }
            KeyCode::Enter => self.start_fetch(),
            KeyCode::Left | KeyCode::Right if self.input_focus == 1 => {
                // Switch the base dir for this download only; the saved
                // default is untouched.
                let n = self.config.base_dirs.len().max(1);
                self.base_dir_index = if key.code == KeyCode::Right {
                    (self.base_dir_index + 1) % n
                } else {
                    (self.base_dir_index + n - 1) % n
                };
            }
            KeyCode::Left if self.input_focus == 2 => {
                let n = self.config.patterns.len().max(1);
                self.pattern_index = (self.pattern_index + n - 1) % n;
            }
            KeyCode::Right if self.input_focus == 2 => {
                let n = self.config.patterns.len().max(1);
                self.pattern_index = (self.pattern_index + 1) % n;
            }
            _ if self.input_focus == 0 => self.edit_repo(key),
            _ => {}
        }
    }

    fn check_space(&mut self) {
        // The selected base may not exist until the download starts.
        let base = crate::config::base_path_for(&self.current_base_dir());
        let path = std::path::absolute(base).ok();
        self.free_space = path
            .as_ref()
            .and_then(|p| p.ancestors().find(|dir| dir.is_dir()))
            .and_then(|dir| fs4::available_space(dir).ok());
    }

    fn refresh_rows(&mut self) {
        // Keep the plan's group order independent of the visible sort order.
        let query = self.filter.to_lowercase();
        self.visible = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.label.to_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect();
        let rows = &self.rows;
        for section in self
            .visible
            .chunk_by_mut(|&a, &b| rows[a].section == rows[b].section)
        {
            match self.sort_order {
                SortOrder::Classification => {} // Filtering preserves the classifier's order.
                SortOrder::Size => section.sort_by_key(|&i| (rows[i].size, &rows[i].label)),
                SortOrder::Name => section.sort_by_key(|&i| &rows[i].label),
            }
        }
        self.row_index = 0;
    }

    fn key_select(&mut self, key: KeyEvent) {
        if self.searching {
            match key.code {
                KeyCode::Esc => {
                    self.filter.clear();
                    self.searching = false;
                }
                KeyCode::Enter => {
                    self.searching = false;
                    return;
                }
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.filter.push(c)
                }
                _ => return,
            }
            self.refresh_rows();
            return;
        }
        if matches!(key.code, KeyCode::Char(' ' | 'a' | 'n')) {
            self.preview_scroll.offset = 0;
            self.status.clear();
        }
        match key.code {
            KeyCode::Char('/') => self.searching = true,
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.refresh_rows();
            }
            KeyCode::Char('s') => {
                let current = self.visible.get(self.row_index).copied();
                self.sort_order = self.sort_order.next();
                self.refresh_rows();
                self.row_index = self
                    .visible
                    .iter()
                    .position(|&i| Some(i) == current)
                    .unwrap_or(0);
            }
            KeyCode::Esc => self.screen = Screen::Input,
            KeyCode::Up => self.row_index = self.row_index.saturating_sub(1),
            KeyCode::Down => {
                if self.row_index + 1 < self.visible.len() {
                    self.row_index += 1;
                }
            }
            KeyCode::Char(' ') => {
                if let Some(&i) = self.visible.get(self.row_index) {
                    let row = &mut self.rows[i];
                    row.checked = !row.checked;
                }
            }
            KeyCode::Char('a') => {
                for &i in &self.visible {
                    let row = &mut self.rows[i];
                    if matches!(row.kind, RowKind::Group(_)) {
                        row.checked = true;
                    }
                }
            }
            KeyCode::Char('n') => {
                for &i in &self.visible {
                    let row = &mut self.rows[i];
                    row.checked = false;
                }
            }
            KeyCode::Enter => {
                if self.selected_groups().is_empty() {
                    self.status = "量子化を1つ以上選択してください".to_string();
                } else {
                    self.plan = self.preview_plan();
                    self.check_space();
                    self.status = String::new();
                    self.confirm_scroll.offset = 0;
                    self.screen = Screen::Confirm;
                }
            }
            code => self.preview_scroll.navigate(code),
        }
    }

    fn key_confirm(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::Select,
            KeyCode::Enter => self.start_download(),
            code => self.confirm_scroll.navigate(code),
        }
    }

    fn key_download(&mut self, key: KeyEvent) {
        let running = matches!(self.download_state, Some(DownloadState::Running { .. }));
        match key.code {
            KeyCode::Char('c') | KeyCode::Esc if running => {
                self.cancel.store(true, Ordering::Relaxed);
                self.log
                    .push("キャンセル中... (.part は保持され、再開できます)".to_string());
            }
            KeyCode::Char('r') if !running => {
                // Resume: rebuild the plan and run again; .part files resume.
                self.plan = self.preview_plan();
                self.start_download();
            }
            KeyCode::Enter | KeyCode::Esc if !running => {
                self.screen = Screen::Input;
                self.download_state = None;
            }
            code => self.download_scroll.navigate(code),
        }
    }

    fn key_settings(&mut self, key: KeyEvent) {
        // Rows: 0 default base dir, 1 new base dir, 2 delete base dir,
        //       3 default pattern, 4 new pattern, 5 delete pattern,
        //       6 memory enabled, 7 limit MB, 8 verify hash
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
            match self.config.save_to(&Config::default_path()) {
                Ok(()) => self.status = "設定を保存しました".to_string(),
                Err(e) => self.status = e,
            }
            // Keep the input screen pattern in sync with the default.
            // The base dir selection is per-download, so it is only clamped
            // here (e.g. after deleting the selected entry).
            self.pattern_index = self
                .config
                .patterns
                .iter()
                .position(|p| p == &self.config.default_pattern)
                .unwrap_or(0);
            if self.base_dir_index >= self.config.base_dirs.len() {
                self.base_dir_index = self.config.default_base_dir_index();
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.screen = self.settings_return;
                self.status = String::new();
            }
            KeyCode::Up => self.settings_focus = self.settings_focus.saturating_sub(1),
            KeyCode::Down | KeyCode::Tab => {
                self.settings_focus = (self.settings_focus + 1).min(8);
            }
            KeyCode::BackTab => self.settings_focus = self.settings_focus.saturating_sub(1),
            KeyCode::Left | KeyCode::Right => {
                let dir: i32 = if key.code == KeyCode::Right { 1 } else { -1 };
                let cycle = |cur: usize, n: usize| -> usize {
                    let n = n.max(1) as i32;
                    (((cur as i32 + dir) % n + n) % n) as usize
                };
                match self.settings_focus {
                    0 => {
                        let next = cycle(
                            self.config.default_base_dir_index(),
                            self.config.base_dirs.len(),
                        );
                        self.config.set_default_base_dir(next);
                    }
                    2 => {
                        self.delete_base_dir_index =
                            cycle(self.delete_base_dir_index, self.config.base_dirs.len());
                    }
                    3 => {
                        let cur = self
                            .config
                            .patterns
                            .iter()
                            .position(|p| p == &self.config.default_pattern)
                            .unwrap_or(0);
                        let next = cycle(cur, self.config.patterns.len());
                        self.config.default_pattern = self.config.patterns[next].clone();
                    }
                    5 => {
                        self.delete_pattern_index =
                            cycle(self.delete_pattern_index, self.config.patterns.len());
                    }
                    _ => {}
                }
            }
            KeyCode::Char(' ') => match self.settings_focus {
                6 => self.config.memory.limit_enabled = !self.config.memory.limit_enabled,
                8 => self.config.verify_hash = !self.config.verify_hash,
                _ => {}
            },
            KeyCode::Enter => match self.settings_focus {
                1 => match self.config.add_base_dir(&self.new_base_dir.clone()) {
                    Ok(()) => {
                        self.new_base_dir.clear();
                        self.status = "ベースディレクトリを追加しました (Ctrl+Sで保存)".to_string();
                    }
                    Err(e) => self.status = e,
                },
                4 => {
                    let p = self.new_pattern.trim().to_string();
                    if !p.is_empty() && !self.config.patterns.contains(&p) {
                        self.config.patterns.push(p);
                        self.new_pattern.clear();
                        self.status = "パターンを追加しました (Ctrl+Sで保存)".to_string();
                    }
                }
                _ => {}
            },
            KeyCode::Delete | KeyCode::Char('d') if matches!(self.settings_focus, 2 | 5) => {
                if self.settings_focus == 2 {
                    match self.config.remove_base_dir(self.delete_base_dir_index) {
                        Ok(removed) => {
                            // Keep the per-download selection pointing at the
                            // same entry where possible.
                            if self.delete_base_dir_index < self.base_dir_index {
                                self.base_dir_index -= 1;
                            } else if self.delete_base_dir_index == self.base_dir_index {
                                self.base_dir_index = self.config.default_base_dir_index();
                            }
                            self.delete_base_dir_index = self
                                .delete_base_dir_index
                                .min(self.config.base_dirs.len() - 1);
                            self.status = format!(
                                "ベースディレクトリ {removed} を削除しました (Ctrl+Sで保存)"
                            );
                        }
                        Err(e) => self.status = e,
                    }
                } else if self.config.patterns.len() > 1 {
                    let removed = self.config.patterns.remove(self.delete_pattern_index);
                    if self.config.default_pattern == removed {
                        self.config.default_pattern = self.config.patterns[0].clone();
                    }
                    self.delete_pattern_index = self
                        .delete_pattern_index
                        .min(self.config.patterns.len() - 1);
                    self.status = format!("パターン {removed} を削除しました (Ctrl+Sで保存)");
                }
            }
            KeyCode::Backspace => match self.settings_focus {
                1 => {
                    self.new_base_dir.pop();
                }
                4 => {
                    self.new_pattern.pop();
                }
                7 => {
                    self.config.memory.limit_mb /= 10;
                }
                _ => {}
            },
            KeyCode::Char(c) => match self.settings_focus {
                1 => self.new_base_dir.push(c),
                4 => self.new_pattern.push(c),
                7 => {
                    if let Some(d) = c.to_digit(10) {
                        self.config.memory.limit_mb =
                            (self.config.memory.limit_mb * 10 + d as u64).min(1_000_000);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    pub fn predicted(&self) -> (usize, usize, usize) {
        predicted_parallelism(
            self.config.memory.limit_enabled,
            self.config.memory.limit_mb,
        )
    }
}

fn build_rows(classification: &Classification) -> Vec<SelectRow> {
    let mut rows = Vec::new();
    for (i, group) in classification.groups.iter().enumerate() {
        rows.push(SelectRow {
            label: format!("{} [{}]", group.label, group.kind.label()),
            size: group.total_size(),
            files: group.files.len(),
            kind: RowKind::Group(i),
            // Preselect when there is a single group (official repo).
            checked: classification.groups.len() == 1,
            section: "量子化",
        });
    }
    for file in &classification.other {
        rows.push(SelectRow {
            label: file.path.clone(),
            size: file.size,
            files: 1,
            kind: RowKind::Optional(file.clone()),
            // README / LICENSE start checked; still toggleable.
            checked: is_default_on_optional(&file.path),
            section: "その他 (任意)",
        });
    }
    for file in &classification.unclassified {
        rows.push(SelectRow {
            label: file.path.clone(),
            size: file.size,
            files: 1,
            kind: RowKind::Optional(file.clone()),
            checked: is_default_on_optional(&file.path),
            section: "未分類 (任意)",
        });
    }
    rows
}

pub async fn run<B: ratatui::backend::Backend>(
    terminal: &mut Terminal<B>,
    config: Config,
) -> anyhow::Result<()> {
    let mut app = App::new(config);
    app.load_history();
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(100));
    loop {
        terminal.draw(|frame| crate::ui::draw(frame, &mut app))?;
        if app.should_quit {
            break;
        }
        tokio::select! {
            maybe_event = events.next() => {
                if let Some(Ok(Event::Key(key))) = maybe_event {
                    if key.kind != crossterm::event::KeyEventKind::Release {
                        app.handle_key(key);
                    }
                }
            }
            Some(ev) = app.rx.recv() => {
                match ev {
                    AppEvent::Fetched(r) => {
                        app.on_fetched(r);
                        if app.screen == Screen::Select && app.remember_repo().is_err() {
                            app.status = "入力履歴を保存できませんでした".into();
                        }
                    }
                    AppEvent::Download(d) => app.on_download_event(d),
                }
            }
            _ = tick.tick() => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> RepoFile {
        RepoFile {
            path: path.to_string(),
            size: 1,
            sha256: None,
        }
    }

    fn populated_app() -> App {
        let mut app = App::new(Config {
            base_dirs: vec!["models".into()],
            default_base_dir: "models".into(),
            ..Config::default()
        });
        let mut data = classify("org/model", &[file("model-Q4_K_M.gguf")]);
        data.always = (0..30)
            .map(|i| file(&format!("config-{i:02}.json")))
            .collect();
        app.on_fetched(Ok(("org".into(), "model".into(), data)));
        app
    }

    fn render(app: &mut App) -> String {
        let mut term = Terminal::new(ratatui::backend::TestBackend::new(80, 16)).unwrap();
        term.draw(|frame| crate::ui::draw(frame, app)).unwrap();
        let screen = term
            .backend()
            .buffer()
            .content
            .chunks(80)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        println!("{screen}");
        screen
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn tui_preview_keeps_summary_and_scrolls_independently() {
        let mut app = populated_app();
        let first = render(&mut app);
        assert!(first.contains("31 B") && first.contains("models") && first.contains("config-00"));
        press(&mut app, KeyCode::PageDown);
        assert!(!render(&mut app).contains("config-00"));
        press(&mut app, KeyCode::End);
        let last = render(&mut app);
        assert!(last.contains("31 B") && last.contains("models") && last.contains("config-29"));
        assert_eq!(app.row_index, 0);
        press(&mut app, KeyCode::Home);
        assert_eq!(render(&mut app), first);
    }

    #[test]
    fn tui_confirm_reaches_last_wrapped_path_and_resets() {
        let mut app = populated_app();
        app.classification.as_mut().unwrap().always[29].path =
            format!("{}/last.json", "長".repeat(90));
        press(&mut app, KeyCode::Enter);
        let first = render(&mut app);
        press(&mut app, KeyCode::Down);
        assert_ne!(render(&mut app), first);
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::PageDown);
        assert!(render(&mut app).contains("last.json"));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        assert_eq!(render(&mut app), first);
    }

    #[test]
    fn tui_live_speed_stops_when_download_ends() {
        for event in [
            DownloadEvent::Finished {
                downloaded_files: 1,
                skipped_files: 0,
            },
            DownloadEvent::Cancelled,
            DownloadEvent::Failed("error".into()),
        ] {
            let mut app = populated_app();
            press(&mut app, KeyCode::Enter);
            app.screen = Screen::Download;
            app.download_state = Some(DownloadState::Running {
                started: Instant::now() - std::time::Duration::from_secs(1),
            });
            app.progress = vec![FileProgress {
                downloaded: 10,
                total: 10,
                ..Default::default()
            }];
            assert!(render(&mut app).contains("B/s"));
            app.on_download_event(event);
            let screen = render(&mut app);
            assert!(!screen.contains("B/s"));
            assert!(screen.contains("ETA --:--"));
        }
    }

    #[test]
    fn tui_active_transfer_appears_before_waiting_files() {
        let mut app = populated_app();
        press(&mut app, KeyCode::Enter);
        app.screen = Screen::Download;
        app.download_state = Some(DownloadState::Running {
            started: Instant::now(),
        });
        app.progress = vec![
            FileProgress {
                total: 10,
                status: "待機中".into(),
                ..Default::default()
            };
            31
        ];
        app.on_download_event(DownloadEvent::FileProgress {
            index: 30,
            downloaded: 3,
            total: 10,
            status: "ダウンロード中".into(),
        });
        assert!(render(&mut app).contains("config-29"));
        app.on_download_event(DownloadEvent::FileDone {
            index: 30,
            skipped: false,
        });
        assert!(!render(&mut app).contains("config-29"));
    }

    #[test]
    fn download_scroll_reaches_last_file_and_returns_to_active_transfer() {
        let mut app = populated_app();
        press(&mut app, KeyCode::Enter);
        app.screen = Screen::Download;
        app.download_state = Some(DownloadState::Running {
            started: Instant::now(),
        });
        app.progress = vec![FileProgress::default(); 31];
        app.progress[30].status = "ダウンロード中".into();
        let first = render(&mut app);
        assert!(first.contains("config-29"));
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Down);
        assert!(render(&mut app).contains("config-28"));
        press(&mut app, KeyCode::PageUp);
        assert!(!render(&mut app).contains("config-28"));
        press(&mut app, KeyCode::Home);
        assert_eq!(render(&mut app), first);
    }

    #[test]
    fn sort_cycle_restores_gguf_first_and_keeps_focus() {
        let mut app = App::new(Config::default());
        let mut files = [file("m-Q4_K_M.gguf"), file("4bit/model.safetensors")];
        files[0].size = 20;
        app.on_fetched(Ok((
            "org".into(),
            "model".into(),
            classify("org/model", &files),
        )));
        for order in [[0, 1], [1, 0], [1, 0], [0, 1]] {
            assert_eq!(app.visible, order);
            assert_eq!(app.visible[app.row_index], 0);
            press(&mut app, KeyCode::Char('s'));
        }
    }

    #[test]
    fn filter_ignores_control_characters_but_keeps_global_exit() {
        let mut app = populated_app();
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Char('Q'));
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert_eq!(app.filter, "Q");
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.should_quit);
    }

    #[test]
    fn filter_and_sort_preserve_checked_rows_and_plan_order() {
        let mut app = App::new(Config::default());
        let mut files = [file("m-Q4_K_M.gguf"), file("m-Q8_0.gguf")];
        files[0].size = 20;
        app.on_fetched(Ok((
            "org".into(),
            "model".into(),
            classify("org/model", &files),
        )));
        for c in "/q8".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.selected_groups(), vec![1]);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.visible, vec![1, 0]);
        for c in "/none".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.selected_groups(), vec![1]);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('a'));
        assert_eq!(app.selected_groups(), vec![0, 1]);
    }

    #[test]
    fn repository_edit_and_filtered_history_restore_draft() {
        let mut app = App::new(Config::default());
        app.history = vec!["other/name".into(), "org/model".into()];
        for c in "mo全del".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        for k in [
            KeyCode::Home,
            KeyCode::Right,
            KeyCode::Right,
            KeyCode::Delete,
            KeyCode::End,
            KeyCode::Up,
        ] {
            press(&mut app, k);
        }
        assert_eq!(app.repo_input, "org/model");
        press(&mut app, KeyCode::Down);
        assert_eq!(app.repo_input, "model");
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert!(app.repo_input.is_empty());
    }

    #[test]
    fn disk_warning_only_when_total_exceeds_available() {
        let mut app = populated_app();
        app.free_space = Some(30);
        assert!(render(&mut app).replace(' ', "").contains("容量不足"));
        app.free_space = Some(31);
        assert!(!render(&mut app).replace(' ', "").contains("容量不足"));
        app.free_space = None;
        assert!(render(&mut app).replace(' ', "").contains("不明"));
    }

    #[test]
    fn readme_and_license_rows_start_checked() {
        let classification = Classification {
            other: vec![
                file("README.md"),
                file("LICENSE"),
                file("imatrix_unsloth.gguf_file"),
            ],
            unclassified: vec![file("mystery.xyz")],
            ..Default::default()
        };
        let rows = build_rows(&classification);
        let checked = |label: &str| rows.iter().find(|r| r.label == label).unwrap().checked;
        assert!(checked("README.md"));
        assert!(checked("LICENSE"));
        assert!(!checked("imatrix_unsloth.gguf_file"));
        assert!(!checked("mystery.xyz"));
    }
}
