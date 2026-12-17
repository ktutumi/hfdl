mod app;
mod classify;
mod config;
mod download;
mod hf_api;
mod plan;
mod ui;

use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::stdout;

fn print_help() {
    println!(
        "hfdl {} - Hugging Face から量子化を選んでダウンロードするTUI\n\n\
         使い方: hfdl [--help | --version]\n\n\
         起動するとTUIが開きます。account/model か HF のURLを入力し、\n\
         量子化を選択してダウンロードします。\n\n\
         設定ファイル: ~/.config/hfdl/config.toml\n\
         認証: HF_TOKEN 環境変数、または ~/.cache/huggingface/token\n\n\
         キー操作:\n\
         \x20 入力画面    ↑↓: 履歴 / Ctrl+U: クリア / Enter: 取得 / Tab: 項目移動 / F2: 設定 / Esc: 終了\n\
         \x20 選択画面    ↑↓: 移動 / Space: 切替 / 検索キー: /  s: 分類順→サイズ順→名前順 / Enter: 確認\n\
         \x20 絞り込み    Enter: 確定 / Esc: 解除 / a・n: 表示中の量子化を選択・項目を解除\n\
         \x20 選択・確認・DL  PgUp/PgDn: ページ移動 / Home/End: 先頭・末尾へ\n\
         \x20 確認画面    ↑↓: 行移動 / Enter: 開始 / Esc: 戻る\n\
         \x20 DL画面      ↑↓: 行移動 / c・Esc: キャンセル / r: 再開\n\
         \x20 設定画面    ↑↓: 移動 / Space: ON・OFF / Ctrl+S: 保存 / Esc: 戻る",
        env!("CARGO_PKG_VERSION")
    );
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("hfdl {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if !args.is_empty() {
        eprintln!("不明な引数: {} (--help を参照)", args.join(" "));
        std::process::exit(2);
    }

    let config = match config::Config::load_from(&config::Config::default_path()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };

    // Restore the terminal even on panic.
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen);
        original_hook(info);
    }));

    enable_raw_mode()?;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(out);
    let mut terminal = Terminal::new(backend)?;

    let result = app::run(&mut terminal, config).await;

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}
