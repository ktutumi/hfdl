use crate::app::{fmt_size, App, DownloadState, Screen, Scroll, SortOrder};
use crate::plan::Plan;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Gauge, List, ListItem, Paragraph, Row, Table, TableState, Wrap,
};
use ratatui::Frame;

fn header(frame: &mut Frame, area: Rect, title: &str) {
    let p = Paragraph::new(Line::from(vec![
        Span::styled(
            " hfdl ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("  {title}")),
    ]));
    frame.render_widget(p, area);
}

fn footer(frame: &mut Frame, area: Rect, app: &App, help: &str) {
    let mut lines = Vec::new();
    if !app.status.is_empty() {
        lines.push(Line::from(Span::styled(
            app.status.clone(),
            Style::default().fg(Color::Yellow),
        )));
    }
    // Wrap between shortcuts, never in the middle of a double-width glyph
    // at the terminal's bottom-right corner.
    let mut line = Line::default().style(Style::default().fg(Color::DarkGray));
    for shortcut in help.split("  ") {
        let span = Span::raw(shortcut);
        if line.width() > 0 && line.width() + 2 + span.width() > area.width as usize {
            lines.push(line);
            line = Line::default().style(Style::default().fg(Color::DarkGray));
        }
        if line.width() > 0 {
            line.push_span("  ");
        }
        line.push_span(span);
    }
    lines.push(line);
    frame.render_widget(Paragraph::new(lines), area);
}

fn chunks(frame: &Frame) -> Vec<Rect> {
    Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .split(frame.area())
        .to_vec()
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    match app.screen {
        Screen::Input => draw_input(frame, app),
        Screen::Select => draw_select(frame, app),
        Screen::Confirm => draw_confirm(frame, app),
        Screen::Download => draw_download(frame, app),
        Screen::Settings => draw_settings(frame, app),
    }
}

fn field(label: &str, value: &str, focused: bool) -> Line<'static> {
    let style = if focused {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    Line::from(vec![
        Span::styled(format!("{label}: "), style),
        Span::raw(value.to_string()),
        if focused {
            Span::styled("▌", Style::default().fg(Color::Cyan))
        } else {
            Span::raw("")
        },
    ])
}

fn not_created_marker(dir: &str) -> &'static str {
    if crate::config::base_path_for(dir).exists() {
        ""
    } else {
        " (未作成)"
    }
}

fn draw_input(frame: &mut Frame, app: &App) {
    let areas = chunks(frame);
    header(frame, areas[0], "リポジトリ入力");
    let parsed = crate::config::parse_repo_input(&app.repo_input).ok();
    let (account, model) = parsed
        .as_ref()
        .map_or(("account", "model"), |(a, m)| (a.as_str(), m.as_str()));
    let dest_preview =
        crate::config::base_path_for(&app.current_base_dir()).join(crate::config::resolve_pattern(
            &app.current_pattern(),
            account,
            model,
            Some("Q4_K_M"),
            "main",
        ));
    let mut repo = field("リポジトリ", "", app.input_focus == 0);
    let (prefix, suffix) = app.repo_input.split_at(app.cursor);
    let width = (areas[1].width as usize).saturating_sub(2 + repo.width());
    let mut start = prefix.len();
    let mut used = 0;
    for (i, c) in prefix.char_indices().rev() {
        used += Span::raw(c.to_string()).width();
        if used > width {
            break;
        }
        start = i;
    }
    repo.spans.insert(1, Span::raw(prefix[start..].to_string()));
    repo.push_span(suffix.to_string());
    let mut lines = vec![
        repo,
        Line::raw("  例: unsloth/Qwen3-8B-GGUF または HF のURL"),
        Line::raw(""),
        field(
            "ベースディレクトリ (←/→)",
            &format!(
                "{}{}{}",
                app.current_base_dir(),
                if app.current_base_dir() == app.config.default_base_dir {
                    " (デフォルト)"
                } else {
                    ""
                },
                not_created_marker(&app.current_base_dir())
            ),
            app.input_focus == 1,
        ),
        field(
            "保存先パターン (←/→)",
            &app.current_pattern(),
            app.input_focus == 2,
        ),
        Line::raw(format!("  保存先の例: {}", dest_preview.display())),
        Line::raw(""),
        Line::raw(if app.loading { "取得中..." } else { "" }),
    ];
    if app.input_focus == 0 && !app.history.is_empty() {
        lines.push(Line::styled(
            "最近のリポジトリ (↑↓ 履歴・入力で絞り込み)",
            Style::default().fg(Color::Cyan),
        ));
        for repo in app.history_matches().take(4) {
            lines.push(Line::raw(format!("  {repo}")));
        }
    }
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" hfdl v0.1 ")),
        areas[1],
    );
    footer(
        frame,
        areas[2],
        app,
        "Enter 取得  ↑↓ 履歴  Ctrl+U クリア  Tab 項目移動  F2 設定  Esc 終了",
    );
}

// Keep the summary outside both scrolling regions. Repeat the full paths in
// the details when a single line cannot show all destinations.
fn summary(
    frame: &mut Frame,
    area: Rect,
    plan: Option<&Plan>,
    free_space: Option<u64>,
    details: &mut Vec<Line<'static>>,
) -> Rect {
    let [top, rest] = Layout::vertical([Constraint::Length(2), Constraint::Min(3)]).areas(area);
    let free = free_space.map(fmt_size).unwrap_or_else(|| "不明".into());
    let Some(plan) = plan else {
        frame.render_widget(
            Line::raw(format!(" 量子化を選択してください  空き {free}")),
            top,
        );
        return rest;
    };
    let bytes = plan.total_size();
    let low = free_space.is_some_and(|n| bytes > n);
    let mut total = Line::default();
    if low {
        total.push_span(Span::styled(
            " ! 容量不足の可能性",
            Style::default().fg(Color::Yellow),
        ));
    }
    total.push_span(Span::styled(
        format!(" 合計 {}  空き {free}", fmt_size(bytes)),
        Style::default().add_modifier(Modifier::BOLD),
    ));
    let count = format!("  {} ファイル", plan.entries.len());
    if total.width() + Span::raw(&count).width() <= top.width as usize {
        total.push_span(count);
    }
    let mut dest = Line::raw(format!(
        " 保存先: {}",
        plan.dest_dirs
            .iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    if dest.width() > top.width as usize {
        for dir in &plan.dest_dirs {
            details.push(Line::raw(format!("保存先: {}", dir.display())));
        }
        if let Some(first) = plan.dest_dirs.first() {
            dest = Line::raw(format!(
                " 保存先 ({}件・詳細は下記): …{}{}",
                plan.dest_dirs.len(),
                std::path::MAIN_SEPARATOR,
                first
                    .file_name()
                    .unwrap_or(first.as_os_str())
                    .to_string_lossy()
            ));
        }
    }
    frame.render_widget(Paragraph::new(vec![total, dest]), top);
    rest
}

fn scroll_block<'a>(
    mut block: Block<'a>,
    area: Rect,
    scroll: &mut Scroll,
    count: usize,
) -> Block<'a> {
    scroll.height = block.inner(area).height;
    let height = usize::from(scroll.height);
    let max = count.saturating_sub(height);
    scroll.offset = scroll.offset.min(max);
    if max > 0 && height > 0 {
        block = block.title_bottom(format!(
            " {}–{} / {count} ",
            scroll.offset + 1,
            scroll.offset + height
        ));
    }
    block
}

fn details_pane(frame: &mut Frame, area: Rect, title: &str, lines: Vec<Line>, scroll: &mut Scroll) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "));
    let inner = block.inner(area);
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    // Ratatui's unstable-rendered-line-info exposes line_count. On upgrades,
    // verify wrapped paths still reach the last line with End.
    let count = text.line_count(inner.width);
    // Paragraph accepts only a u16 vertical offset.
    let count = count.min(u16::MAX as usize + usize::from(inner.height));
    let block = scroll_block(block, area, scroll, count);
    frame.render_widget(block, area);
    frame.render_widget(text.scroll((scroll.offset as u16, 0)), inner);
}

fn draw_select(frame: &mut Frame, app: &mut App) {
    let areas = chunks(frame);
    header(
        frame,
        areas[0],
        &format!("量子化の選択  {}/{}", app.account, app.model),
    );
    let plan = app.preview_plan();
    let mut lines = Vec::new();
    let content = summary(frame, areas[1], plan.as_ref(), app.free_space, &mut lines);
    let narrow = content.width < 96;
    let body = Layout::default()
        .direction(if narrow {
            Direction::Vertical
        } else {
            Direction::Horizontal
        })
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(content);
    let mut rows = Vec::new();
    let mut selected = None;
    let mut section = "";
    for (pos, &index) in app.visible.iter().enumerate() {
        let row = &app.rows[index];
        if row.section != section {
            section = row.section;
            rows.push(
                Row::new(vec![
                    Line::raw(section),
                    Line::raw("件数").right_aligned(),
                    Line::raw("サイズ").right_aligned(),
                ])
                .style(Style::default().fg(Color::Cyan)),
            );
        }
        if pos == app.row_index {
            selected = Some(rows.len());
        }
        let check = if row.checked { "[x]" } else { "[ ]" };
        rows.push(Row::new(vec![
            Line::raw(format!("{check} {}", row.label)),
            Line::raw(row.files.to_string()).right_aligned(),
            Line::raw(fmt_size(row.size)).right_aligned(),
        ]));
    }
    if rows.is_empty() {
        rows.push(Row::new(["該当なし"]));
    }
    let sort = match app.sort_order {
        SortOrder::Classification => "分類順",
        SortOrder::Size => "サイズ順",
        SortOrder::Name => "名前順",
    };
    let title = if app.searching || !app.filter.is_empty() {
        format!(
            " {sort} /{}{} ",
            app.filter,
            if app.searching { "▌" } else { "" }
        )
    } else {
        format!(" 選択・{sort} ")
    };
    let table = Table::new(
        rows,
        [
            Constraint::Min(8),
            Constraint::Length(5),
            Constraint::Length(12),
        ],
    )
    .block(Block::default().borders(Borders::ALL).title(title))
    .row_highlight_style(
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    )
    .highlight_symbol("> ");
    frame.render_stateful_widget(
        table,
        body[0],
        &mut TableState::default().with_selected(selected),
    );

    // Right pane: auto-added files for the current selection.
    if let Some(classification) = &app.classification {
        lines.push(Line::from(Span::styled(
            "自動で追加されるファイル",
            Style::default().add_modifier(Modifier::BOLD),
        )));
        for f in &classification.always {
            lines.push(Line::raw(format!(
                "  [常時] {} ({})",
                f.path,
                fmt_size(f.size)
            )));
        }
        for f in &classification.multimodal {
            lines.push(Line::raw(format!(
                "  [マルチモーダル] {} ({})",
                f.path,
                fmt_size(f.size)
            )));
        }
        if let Some(plan) = plan {
            for e in &plan.entries {
                if e.category.contains("mmproj") || e.category == "MTP" || e.category == "DFlash" {
                    lines.push(Line::raw(format!(
                        "  [{}] {} ({})",
                        e.category,
                        e.source.path,
                        fmt_size(e.source.size)
                    )));
                }
            }
            for notice in &plan.notices {
                lines.push(Line::from(Span::styled(
                    format!("  ! {notice}"),
                    Style::default().fg(Color::Yellow),
                )));
            }
        }
    }
    details_pane(frame, body[1], "プレビュー", lines, &mut app.preview_scroll);
    footer(
        frame,
        areas[2],
        app,
        if app.searching {
            "検索  Enter 確定  Esc 解除"
        } else if narrow {
            "↑↓ 移動  Space 切替  / 検索  s 並替  Enter 確認  Esc 解除・戻る  PgUp/PgDn 詳細"
        } else {
            "↑↓ 移動  Space 切替  / 検索  s 並替  a 全量子化  n 解除  Enter 確認  Esc 解除・戻る  PgUp/PgDn・Home/End 詳細"
        },
    );
}

fn draw_confirm(frame: &mut Frame, app: &mut App) {
    let areas = chunks(frame);
    header(frame, areas[0], "ダウンロード確認");
    let mut lines = Vec::new();
    let content = summary(
        frame,
        areas[1],
        app.plan.as_ref(),
        app.free_space,
        &mut lines,
    );
    if let Some(plan) = &app.plan {
        lines.push(Line::raw(format!(
            "リポジトリ: {}/{} (main)",
            app.account, app.model
        )));
        lines.push(Line::raw(format!(
            "メモリ制限: {} / ハッシュ検証: {}",
            if app.config.memory.limit_enabled {
                format!("{}MB", app.config.memory.limit_mb)
            } else {
                "OFF".to_string()
            },
            if app.config.verify_hash { "ON" } else { "OFF" }
        )));
        for notice in &plan.notices {
            lines.push(Line::from(Span::styled(
                format!("! {notice}"),
                Style::default().fg(Color::Yellow),
            )));
        }
        lines.push(Line::raw(""));
        for e in &plan.entries {
            lines.push(Line::raw(format!(
                "  [{}] {} ({}) -> {}",
                e.category,
                e.source.path,
                fmt_size(e.source.size),
                e.dest.display()
            )));
        }
    }
    details_pane(frame, content, "確認", lines, &mut app.confirm_scroll);
    footer(
        frame,
        areas[2],
        app,
        "Enter 開始  Esc 選択へ戻る  ↑↓ 行移動  PgUp/PgDn ページ移動  Home/End 先頭・末尾",
    );
}

fn draw_download(frame: &mut Frame, app: &mut App) {
    let areas = chunks(frame);
    header(frame, areas[0], "ダウンロード");
    let body = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(3),
            Constraint::Length(7),
        ])
        .split(areas[1]);

    let total = app.total_size();
    let downloaded = app.total_downloaded();
    let ratio = if total > 0 {
        (downloaded as f64 / total as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (speed, eta) = match &app.download_state {
        Some(DownloadState::Running { started }) => {
            let elapsed = started.elapsed().as_secs_f64();
            if elapsed > 0.5 && downloaded > 0 {
                let speed = downloaded as f64 / elapsed;
                let eta = if speed > 0.0 && total > downloaded {
                    format!(
                        "{:02}:{:02}",
                        ((total - downloaded) as f64 / speed / 60.0) as u64,
                        (((total - downloaded) as f64 / speed) % 60.0) as u64
                    )
                } else {
                    "--:--".to_string()
                };
                (format!("{}/s", fmt_size(speed as u64)), eta)
            } else {
                ("-".to_string(), "--:--".to_string())
            }
        }
        _ => ("-".to_string(), "--:--".to_string()),
    };
    let gauge = Gauge::default()
        .block(Block::default().borders(Borders::ALL).title(format!(
            " 全体 {} / {}  速度 {}  ETA {} ",
            fmt_size(downloaded),
            fmt_size(total),
            speed,
            eta
        )))
        .ratio(ratio)
        .label(format!("{:.1}%", ratio * 100.0));
    frame.render_widget(gauge, body[0]);

    let file_block = scroll_block(
        Block::default().borders(Borders::ALL).title(" ファイル "),
        body[1],
        &mut app.download_scroll,
        app.progress.len(),
    );
    let mut items: Vec<ListItem> = Vec::new();
    if let Some(plan) = &app.plan {
        // Sort references only: download events still address the original indices.
        let mut files: Vec<_> = plan.entries.iter().zip(&app.progress).collect();
        files.sort_by_key(|(_, p)| match p.status.as_str() {
            "ダウンロード中" if !p.done => 0,
            "検証中" if !p.done => 1,
            _ if !p.done => 2,
            _ => 3,
        });
        for (entry, p) in files
            .into_iter()
            .skip(app.download_scroll.offset)
            .take(app.download_scroll.height as usize)
        {
            let pct = if p.total > 0 {
                p.downloaded as f64 / p.total as f64 * 100.0
            } else {
                100.0
            };
            if body[1].width < 96 {
                items.push(ListItem::new(format!(
                    "{pct:5.1}% [{}] {}",
                    p.status,
                    entry.source.basename()
                )));
                continue;
            }
            let bar_width = 20usize;
            let filled = ((pct / 100.0) * bar_width as f64) as usize;
            let bar = format!(
                "{}{}",
                "█".repeat(filled.min(bar_width)),
                "░".repeat(bar_width - filled.min(bar_width))
            );
            items.push(ListItem::new(Line::from(vec![
                Span::raw(format!("{bar} {pct:5.1}% ")),
                Span::raw(format!("{} ", entry.source.basename())),
                Span::styled(
                    format!(
                        "{} / {} [{}]",
                        fmt_size(p.downloaded),
                        fmt_size(p.total),
                        p.status
                    ),
                    Style::default().fg(Color::DarkGray),
                ),
            ])));
        }
    }
    frame.render_widget(List::new(items).block(file_block), body[1]);

    let mut lines: Vec<Line> = Vec::new();
    match &app.download_state {
        Some(DownloadState::Running { .. }) => lines.push(Line::raw("ダウンロード中...")),
        Some(DownloadState::Finished {
            downloaded_files,
            skipped_files,
        }) => {
            lines.push(Line::from(Span::styled(
                format!(
                    "完了: {downloaded_files} ファイルをダウンロード、{skipped_files} ファイルをスキップ"
                ),
                Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
            )));
            if let Some(plan) = &app.plan {
                for dir in &plan.dest_dirs {
                    lines.push(Line::raw(format!("保存先: {}", dir.display())));
                }
            }
        }
        Some(DownloadState::Failed(msg)) => {
            lines.push(Line::from(Span::styled(
                format!("エラー: {msg}"),
                Style::default().fg(Color::Red),
            )));
        }
        Some(DownloadState::Cancelled) => {
            lines.push(Line::from(Span::styled(
                "キャンセルしました。.part は保持されているので r で再開できます",
                Style::default().fg(Color::Yellow),
            )));
        }
        None => {}
    }
    for log in &app.log {
        lines.push(Line::styled(
            log.clone(),
            Style::default().fg(Color::DarkGray),
        ));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().borders(Borders::ALL).title(" 状態 "))
            .wrap(Wrap { trim: false }),
        body[2],
    );

    let help = match &app.download_state {
        Some(DownloadState::Running { .. }) => "c / Esc キャンセル (.part保持)  Ctrl+C 終了  ↑↓ 行移動  PgUp/PgDn ページ  Home/End 先頭・末尾",
        _ => "r 再開・再実行  Enter・Esc 入力画面へ  Ctrl+C 終了  ↑↓ 行移動  PgUp/PgDn ページ  Home/End 先頭・末尾",
    };
    footer(frame, areas[2], app, help);
}

fn draw_settings(frame: &mut Frame, app: &App) {
    let areas = chunks(frame);
    header(frame, areas[0], "設定");
    let (files, chunks_n, conn) = app.predicted();
    let delete_base_target = app
        .config
        .base_dirs
        .get(app.delete_base_dir_index)
        .cloned()
        .unwrap_or_default();
    let delete_pattern_target = app
        .config
        .patterns
        .get(app.delete_pattern_index)
        .cloned()
        .unwrap_or_default();
    let registered_base_dirs = app
        .config
        .base_dirs
        .iter()
        .map(|d| {
            format!(
                "{}{}{}",
                d,
                if d == &app.config.default_base_dir {
                    " (デフォルト)"
                } else {
                    ""
                },
                not_created_marker(d)
            )
        })
        .collect::<Vec<_>>()
        .join(" , ");
    let onoff = |b: bool| if b { "ON" } else { "OFF" };
    let lines = vec![
        field(
            "デフォルトベースディレクトリ (←/→)",
            &app.config.default_base_dir,
            app.settings_focus == 0,
        ),
        Line::raw(format!("  登録ベースディレクトリ: {registered_base_dirs}")),
        field(
            "ベースディレクトリ追加 (Enterで追加)",
            &app.new_base_dir,
            app.settings_focus == 1,
        ),
        field(
            "ベースディレクトリ削除 (←/→で選択, dで削除)",
            &delete_base_target,
            app.settings_focus == 2,
        ),
        Line::raw(""),
        field(
            "デフォルトパターン (←/→)",
            &app.config.default_pattern,
            app.settings_focus == 3,
        ),
        Line::raw(format!(
            "  登録パターン: {}",
            app.config.patterns.join(" , ")
        )),
        field(
            "パターン追加 (Enterで追加)",
            &app.new_pattern,
            app.settings_focus == 4,
        ),
        field(
            "パターン削除 (←/→で選択, dで削除)",
            &delete_pattern_target,
            app.settings_focus == 5,
        ),
        Line::raw(""),
        field(
            "メモリ制限 (Space)",
            onoff(app.config.memory.limit_enabled),
            app.settings_focus == 6,
        ),
        field(
            "メモリ上限 MB",
            &app.config.memory.limit_mb.to_string(),
            app.settings_focus == 7,
        ),
        Line::raw(format!(
            "  予測並列数: ファイル最大{files} × チャンク{chunks_n} (接続最大{conn})"
        )),
        Line::raw("  ※ バッファのソフト上限です (RSS上限ではありません)"),
        field(
            "SHA-256検証 (Space)",
            onoff(app.config.verify_hash),
            app.settings_focus == 8,
        ),
        Line::raw(""),
        Line::raw(format!(
            "設定ファイル: {}",
            crate::config::Config::default_path().display()
        )),
    ];
    let focused = [0u16, 2, 3, 5, 7, 8, 10, 11, 14][app.settings_focus];
    let offset = (focused + 1).saturating_sub(areas[1].height.saturating_sub(2));
    frame.render_widget(
        Paragraph::new(lines)
            .scroll((offset, 0))
            .block(Block::default().borders(Borders::ALL).title(" 設定 ")),
        areas[1],
    );
    footer(frame, areas[2], app, "↑/↓: 移動 / Ctrl+S: 保存 / Esc: 戻る");
}
