use crate::app::{fmt_size, App, DownloadState, Screen};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, List, ListItem, ListState, Paragraph, Wrap};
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
    lines.push(Line::from(Span::styled(
        help.to_string(),
        Style::default().fg(Color::DarkGray),
    )));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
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

pub fn draw(frame: &mut Frame, app: &App) {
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
    let dest_preview =
        crate::config::base_path_for(&app.current_base_dir()).join(crate::config::resolve_pattern(
            &app.current_pattern(),
            "account",
            "model",
            Some("Q4_K_M"),
            "main",
        ));
    let lines = vec![
        Line::raw(""),
        field("リポジトリ", &app.repo_input, app.input_focus == 0),
        Line::raw("  例: unsloth/Qwen3-8B-GGUF / https://huggingface.co/unsloth/Qwen3-8B-GGUF"),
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
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" hfdl v0.1 ")),
        areas[1],
    );
    footer(
        frame,
        areas[2],
        app,
        "Enter: ファイル一覧を取得 / Tab: 項目移動 / F2: 設定 / Esc: 終了 / Ctrl+C: 終了",
    );
}

fn draw_select(frame: &mut Frame, app: &App) {
    let areas = chunks(frame);
    header(
        frame,
        areas[0],
        &format!("量子化の選択  {}/{}", app.account, app.model),
    );
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(areas[1]);

    let mut items: Vec<ListItem> = Vec::new();
    let mut last_section = "";
    for row in &app.rows {
        if row.section != last_section {
            items.push(ListItem::new(Line::from(Span::styled(
                format!("── {} ──", row.section),
                Style::default().fg(Color::DarkGray),
            ))));
            last_section = row.section;
        }
        let check = if row.checked { "[x]" } else { "[ ]" };
        items.push(ListItem::new(Line::from(vec![
            Span::raw(format!("{check} {}", row.label)),
            Span::styled(
                format!("  {}", row.detail),
                Style::default().fg(Color::DarkGray),
            ),
        ])));
    }
    // Map row_index to list index accounting for section headers.
    let mut list_index = 0usize;
    let mut last_section = "";
    for (i, row) in app.rows.iter().enumerate() {
        if row.section != last_section {
            list_index += 1;
            last_section = row.section;
        }
        if i == app.row_index {
            break;
        }
        list_index += 1;
    }
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" 選択 (Spaceで切替) "),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    let mut state = ListState::default();
    if !app.rows.is_empty() {
        state.select(Some(list_index));
    }
    frame.render_stateful_widget(list, body[0], &mut state);

    // Right pane: auto-added files and totals for the current selection.
    let mut lines: Vec<Line> = Vec::new();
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
        if let Some(plan) = app.preview_plan() {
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
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(
                format!(
                    "合計: {} ファイル / {}",
                    plan.entries.len(),
                    fmt_size(plan.total_size())
                ),
                Style::default().add_modifier(Modifier::BOLD),
            )));
            for dir in &plan.dest_dirs {
                lines.push(Line::raw(format!("保存先: {}", dir.display())));
            }
        } else {
            lines.push(Line::raw(""));
            lines.push(Line::raw("量子化を選択してください"));
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().borders(Borders::ALL).title(" プレビュー "))
            .wrap(Wrap { trim: false }),
        body[1],
    );
    footer(
        frame,
        areas[2],
        app,
        "↑/↓: 移動 / Space: 選択切替 / a: 全量子化を選択 / n: 全解除 / Enter: 確認へ / Esc: 戻る",
    );
}

fn draw_confirm(frame: &mut Frame, app: &App) {
    let areas = chunks(frame);
    header(frame, areas[0], "ダウンロード確認");
    let mut lines: Vec<Line> = Vec::new();
    if let Some(plan) = &app.plan {
        lines.push(Line::raw(format!(
            "リポジトリ: {}/{} (main)",
            app.account, app.model
        )));
        for dir in &plan.dest_dirs {
            lines.push(Line::raw(format!("保存先: {}", dir.display())));
        }
        lines.push(Line::from(Span::styled(
            format!(
                "合計: {} ファイル / {}",
                plan.entries.len(),
                fmt_size(plan.total_size())
            ),
            Style::default().add_modifier(Modifier::BOLD),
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
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().borders(Borders::ALL).title(" 確認 "))
            .wrap(Wrap { trim: false }),
        areas[1],
    );
    footer(
        frame,
        areas[2],
        app,
        "Enter: ダウンロード開始 / Esc: 選択へ戻る",
    );
}

fn draw_download(frame: &mut Frame, app: &App) {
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
    let (speed, eta) = match app.download_started {
        Some(start) => {
            let elapsed = start.elapsed().as_secs_f64();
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
        None => ("-".to_string(), "--:--".to_string()),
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

    let mut items: Vec<ListItem> = Vec::new();
    if let Some(plan) = &app.plan {
        for (entry, p) in plan.entries.iter().zip(&app.progress) {
            let pct = if p.total > 0 {
                p.downloaded as f64 / p.total as f64 * 100.0
            } else {
                100.0
            };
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
    frame.render_widget(
        List::new(items).block(Block::default().borders(Borders::ALL).title(" ファイル ")),
        body[1],
    );

    let mut lines: Vec<Line> = Vec::new();
    match &app.download_state {
        Some(DownloadState::Running) => lines.push(Line::raw("ダウンロード中...")),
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
        Some(DownloadState::Running) => "c / Esc: キャンセル (.part保持) / Ctrl+C: 終了",
        _ => "r: 再開・再実行 / Enter・Esc: 入力画面へ / Ctrl+C: 終了",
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
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" 設定 ")),
        areas[1],
    );
    footer(frame, areas[2], app, "↑/↓: 移動 / Ctrl+S: 保存 / Esc: 戻る");
}
