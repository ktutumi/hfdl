//! Download engine: parallel files/chunks bounded by the soft memory
//! budget, Range resume from `.part`, SHA-256 verification.

use crate::config::{connections_for, predicted_parallelism, MemoryConfig};
use crate::hf_api::download_url;
use crate::plan::PlanEntry;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio::task::JoinSet;

#[derive(Debug, Clone)]
pub enum DownloadEvent {
    FileProgress {
        index: usize,
        downloaded: u64,
        total: u64,
        status: String,
    },
    FileDone {
        index: usize,
        skipped: bool,
    },
    Log(String),
    Finished {
        downloaded_files: usize,
        skipped_files: usize,
    },
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PartMeta {
    size: u64,
    chunk_size: u64,
    completed: Vec<bool>,
}

pub fn chunk_size_for(size: u64) -> u64 {
    // Aim for up to ~32 chunks, between 4MiB and 64MiB each.
    if size == 0 {
        return 1;
    }
    (size / 32).clamp(4 * 1024 * 1024, 64 * 1024 * 1024)
}

pub fn plan_ranges(size: u64, chunk_size: u64) -> Vec<(u64, u64)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < size {
        let end = (start + chunk_size).min(size);
        ranges.push((start, end));
        start = end;
    }
    if ranges.is_empty() {
        ranges.push((0, 0));
    }
    ranges
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

fn meta_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part.meta.json");
    PathBuf::from(s)
}

async fn sha256_of_file(
    path: &Path,
    progress: Option<(&mpsc::UnboundedSender<DownloadEvent>, usize, u64)>,
) -> Result<String, String> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("{} を開けません: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut done: u64 = 0;
    loop {
        let n = file
            .read(&mut buf)
            .await
            .map_err(|e| format!("{} の読み取りに失敗: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        if let Some((tx, index, total)) = progress {
            let _ = tx.send(DownloadEvent::FileProgress {
                index,
                downloaded: done.min(total),
                total,
                status: "検証中".to_string(),
            });
        }
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[derive(PartialEq)]
enum Outcome {
    Downloaded,
    Skipped,
    Cancelled,
}

struct Ctx {
    client: reqwest::Client,
    repo: String,
    revision: String,
    token: Option<String>,
    verify_hash: bool,
    conn_sem: Arc<Semaphore>,
    verify_lock: Arc<Mutex<()>>,
    tx: mpsc::UnboundedSender<DownloadEvent>,
    cancel: Arc<AtomicBool>,
}

pub async fn run_download(
    client: reqwest::Client,
    repo: String,
    revision: String,
    entries: Vec<PlanEntry>,
    memory: MemoryConfig,
    verify_hash: bool,
    token: Option<String>,
    tx: mpsc::UnboundedSender<DownloadEvent>,
    cancel: Arc<AtomicBool>,
) {
    let connections = connections_for(memory.limit_enabled, memory.limit_mb);
    let (parallel_files, _, _) = predicted_parallelism(memory.limit_enabled, memory.limit_mb);
    let _ = tx.send(DownloadEvent::Log(format!(
        "並列数: ファイル最大{parallel_files} / 接続最大{connections} (メモリ制限 {})",
        if memory.limit_enabled {
            format!("{}MB", memory.limit_mb)
        } else {
            "OFF".to_string()
        }
    )));

    let ctx = Arc::new(Ctx {
        client,
        repo,
        revision,
        token,
        verify_hash,
        conn_sem: Arc::new(Semaphore::new(connections)),
        verify_lock: Arc::new(Mutex::new(())),
        tx: tx.clone(),
        cancel: cancel.clone(),
    });
    let file_sem = Arc::new(Semaphore::new(parallel_files.max(1)));

    let mut join = JoinSet::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let ctx = ctx.clone();
        let file_sem = file_sem.clone();
        join.spawn(async move {
            let _permit = file_sem.acquire_owned().await.expect("semaphore open");
            if ctx.cancel.load(Ordering::Relaxed) {
                return Ok(Outcome::Cancelled);
            }
            download_one(&ctx, index, &entry).await
        });
    }

    let mut downloaded = 0usize;
    let mut skipped = 0usize;
    let mut first_error: Option<String> = None;
    while let Some(res) = join.join_next().await {
        match res {
            Ok(Ok(Outcome::Downloaded)) => downloaded += 1,
            Ok(Ok(Outcome::Skipped)) => skipped += 1,
            Ok(Ok(Outcome::Cancelled)) => {}
            Ok(Err(e)) => {
                if first_error.is_none() {
                    first_error = Some(e);
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(format!("ダウンロードタスクが異常終了しました: {e}"));
                    cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    if let Some(e) = first_error {
        if e.contains("キャンセル") {
            let _ = tx.send(DownloadEvent::Cancelled);
        } else {
            let _ = tx.send(DownloadEvent::Failed(e));
        }
    } else if cancel.load(Ordering::Relaxed) {
        let _ = tx.send(DownloadEvent::Cancelled);
    } else {
        let _ = tx.send(DownloadEvent::Finished {
            downloaded_files: downloaded,
            skipped_files: skipped,
        });
    }
}

async fn download_one(ctx: &Ctx, index: usize, entry: &PlanEntry) -> Result<Outcome, String> {
    let dest = &entry.dest;
    let size = entry.source.size;
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("{} を作成できません: {e}", parent.display()))?;
    }

    // Existing file: skip only on size (+ hash when verification is on).
    if let Ok(meta) = tokio::fs::metadata(dest).await {
        if meta.len() == size {
            let ok = if ctx.verify_hash {
                match &entry.source.sha256 {
                    Some(expected) => {
                        let _guard = ctx.verify_lock.lock().await;
                        match sha256_of_file(dest, Some((&ctx.tx, index, size))).await {
                            Ok(actual) => &actual == expected,
                            Err(_) => false,
                        }
                    }
                    None => true,
                }
            } else {
                true
            };
            if ok {
                let _ = ctx.tx.send(DownloadEvent::FileProgress {
                    index,
                    downloaded: size,
                    total: size,
                    status: "スキップ".to_string(),
                });
                let _ = ctx.tx.send(DownloadEvent::FileDone {
                    index,
                    skipped: true,
                });
                return Ok(Outcome::Skipped);
            }
            let _ = ctx.tx.send(DownloadEvent::Log(format!(
                "{} は既存ファイルとハッシュが一致しないため再ダウンロードします",
                entry.source.path
            )));
        }
    }

    if size == 0 {
        tokio::fs::write(dest, b"")
            .await
            .map_err(|e| format!("{} を作成できません: {e}", dest.display()))?;
        let _ = ctx.tx.send(DownloadEvent::FileDone {
            index,
            skipped: false,
        });
        return Ok(Outcome::Downloaded);
    }

    let part = part_path(dest);
    let meta_file = meta_path(dest);
    let chunk_size = chunk_size_for(size);
    let ranges = plan_ranges(size, chunk_size);

    // Decide resume state.
    let mut completed = vec![false; ranges.len()];
    let mut sequential_from: Option<u64> = None;
    let part_len = tokio::fs::metadata(&part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    let saved_meta: Option<PartMeta> = tokio::fs::read_to_string(&meta_file)
        .await
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    match saved_meta {
        Some(m)
            if m.size == size
                && m.chunk_size == chunk_size
                && m.completed.len() == ranges.len()
                && part_len == size =>
        {
            completed = m.completed;
        }
        _ if part_len > 0 && part_len < size => {
            // A .part without usable metadata: treat as a downloaded prefix.
            sequential_from = Some(part_len);
        }
        _ => {
            // Fresh start: preallocate so chunks can write at offsets.
            let file = tokio::fs::File::create(&part)
                .await
                .map_err(|e| format!("{} を作成できません: {e}", part.display()))?;
            file.set_len(size)
                .await
                .map_err(|e| format!("{} の確保に失敗: {e}", part.display()))?;
            drop(file);
            save_meta(&meta_file, size, chunk_size, &completed).await;
        }
    }

    let already: u64 = if let Some(from) = sequential_from {
        from
    } else {
        ranges
            .iter()
            .zip(&completed)
            .filter(|(_, done)| **done)
            .map(|((s, e), _)| e - s)
            .sum()
    };
    let downloaded = Arc::new(AtomicU64::new(already));

    // Progress ticker (avoids flooding the channel per network chunk).
    let ticker_done = Arc::new(AtomicBool::new(false));
    let ticker = {
        let tx = ctx.tx.clone();
        let downloaded = downloaded.clone();
        let ticker_done = ticker_done.clone();
        tokio::spawn(async move {
            loop {
                let _ = tx.send(DownloadEvent::FileProgress {
                    index,
                    downloaded: downloaded.load(Ordering::Relaxed).min(size),
                    total: size,
                    status: "ダウンロード中".to_string(),
                });
                if ticker_done.load(Ordering::Relaxed) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        })
    };

    let result = download_ranges(
        ctx,
        entry,
        &part,
        &ranges,
        &mut completed,
        sequential_from,
        &downloaded,
    )
    .await;
    // Persist chunk completion even on cancel/error so resume works.
    if sequential_from.is_none() {
        save_meta(&meta_file, size, chunk_size, &completed).await;
    }
    ticker_done.store(true, Ordering::Relaxed);
    let _ = ticker.await;
    result?;

    if ctx.cancel.load(Ordering::Relaxed) {
        return Ok(Outcome::Cancelled);
    }

    // Verify before rename.
    if ctx.verify_hash {
        if let Some(expected) = &entry.source.sha256 {
            let _guard = ctx.verify_lock.lock().await;
            let actual = sha256_of_file(&part, Some((&ctx.tx, index, size))).await?;
            if &actual != expected {
                // Corrupt data: discard so the next run starts clean.
                let _ = tokio::fs::remove_file(&part).await;
                let _ = tokio::fs::remove_file(&meta_file).await;
                return Err(format!(
                    "{} のSHA-256が一致しません (expected {expected}, got {actual})。再実行してください",
                    entry.source.path
                ));
            }
        }
    }

    if dest.exists() {
        let _ = tokio::fs::remove_file(dest).await;
    }
    tokio::fs::rename(&part, dest)
        .await
        .map_err(|e| format!("{} へのリネームに失敗: {e}", dest.display()))?;
    let _ = tokio::fs::remove_file(&meta_file).await;
    let _ = ctx.tx.send(DownloadEvent::FileProgress {
        index,
        downloaded: size,
        total: size,
        status: "完了".to_string(),
    });
    let _ = ctx.tx.send(DownloadEvent::FileDone {
        index,
        skipped: false,
    });
    Ok(Outcome::Downloaded)
}

async fn save_meta(path: &Path, size: u64, chunk_size: u64, completed: &[bool]) {
    let meta = PartMeta {
        size,
        chunk_size,
        completed: completed.to_vec(),
    };
    if let Ok(text) = serde_json::to_string(&meta) {
        let _ = tokio::fs::write(path, text).await;
    }
}

async fn download_ranges(
    ctx: &Ctx,
    entry: &PlanEntry,
    part: &Path,
    ranges: &[(u64, u64)],
    completed: &mut [bool],
    sequential_from: Option<u64>,
    downloaded: &Arc<AtomicU64>,
) -> Result<(), String> {
    if let Some(from) = sequential_from {
        download_chunk(ctx, entry, part, from, entry.source.size, downloaded).await?;
        return Ok(());
    }
    let mut join = JoinSet::new();
    for (i, &(start, end)) in ranges.iter().enumerate() {
        if completed[i] {
            continue;
        }
        let client = ctx.client.clone();
        let url = download_url(&ctx.repo, &ctx.revision, &entry.source.path);
        let token = ctx.token.clone();
        let part = part.to_path_buf();
        let sem = ctx.conn_sem.clone();
        let cancel = ctx.cancel.clone();
        let downloaded = downloaded.clone();
        let name = entry.source.path.clone();
        join.spawn(async move {
            let _permit = sem.acquire_owned().await.expect("semaphore open");
            download_chunk_raw(
                &client,
                &url,
                token.as_deref(),
                &part,
                start,
                end,
                &downloaded,
                &cancel,
                &name,
            )
            .await
            .map(|_| i)
        });
    }
    let mut first_error = None;
    while let Some(res) = join.join_next().await {
        match res {
            Ok(Ok(i)) => completed[i] = true,
            Ok(Err(e)) => {
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(format!("チャンクタスクが異常終了しました: {e}"));
                }
            }
        }
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

async fn download_chunk(
    ctx: &Ctx,
    entry: &PlanEntry,
    part: &Path,
    start: u64,
    end: u64,
    downloaded: &Arc<AtomicU64>,
) -> Result<(), String> {
    let _permit = ctx
        .conn_sem
        .clone()
        .acquire_owned()
        .await
        .expect("semaphore open");
    let url = download_url(&ctx.repo, &ctx.revision, &entry.source.path);
    download_chunk_raw(
        &ctx.client,
        &url,
        ctx.token.as_deref(),
        part,
        start,
        end,
        downloaded,
        &ctx.cancel,
        &entry.source.path,
    )
    .await
}

/// Download one byte range with bounded retries, writing at its offset.
#[allow(clippy::too_many_arguments)]
async fn download_chunk_raw(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    part: &Path,
    start: u64,
    end: u64,
    downloaded: &Arc<AtomicU64>,
    cancel: &Arc<AtomicBool>,
    name: &str,
) -> Result<(), String> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match try_chunk(
            client, url, token, part, start, end, downloaded, cancel, name,
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(e) => {
                if cancel.load(Ordering::Relaxed) {
                    return Err("キャンセルされました".to_string());
                }
                if attempt >= 3 || e.starts_with("HTTP 4") && !e.starts_with("HTTP 429") {
                    return Err(e);
                }
                tokio::time::sleep(std::time::Duration::from_millis(500 * attempt)).await;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn try_chunk(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
    part: &Path,
    start: u64,
    end: u64,
    downloaded: &Arc<AtomicU64>,
    cancel: &Arc<AtomicBool>,
    name: &str,
) -> Result<(), String> {
    let mut req = client.get(url).header(
        reqwest::header::RANGE,
        format!("bytes={}-{}", start, end - 1),
    );
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("{name} のダウンロード接続に失敗: {e}"))?;
    let status = resp.status();
    if status.as_u16() == 200 && start > 0 {
        return Err(format!(
            "{name}: サーバがRangeリクエストを受け付けませんでした"
        ));
    }
    if !status.is_success() {
        let hint = match status.as_u16() {
            401 | 403 => " (gated repo の可能性があります。HF_TOKEN を確認してください)",
            404 => " (ファイルが見つかりません)",
            _ => "",
        };
        return Err(format!("HTTP {} {name}{hint}", status.as_u16()));
    }

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(part)
        .await
        .map_err(|e| format!("{} を開けません: {e}", part.display()))?;
    file.seek(std::io::SeekFrom::Start(start))
        .await
        .map_err(|e| format!("シークに失敗: {e}"))?;

    let mut written: u64 = 0;
    let want = end - start;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::Relaxed) {
            // Roll back this chunk's progress accounting.
            downloaded.fetch_sub(written, Ordering::Relaxed);
            return Err("キャンセルされました".to_string());
        }
        let chunk = chunk.map_err(|e| {
            downloaded.fetch_sub(written, Ordering::Relaxed);
            format!("{name} の受信中にエラー: {e}")
        })?;
        let take = ((want - written) as usize).min(chunk.len());
        file.write_all(&chunk[..take])
            .await
            .map_err(|e| format!("{} への書き込みに失敗: {e}", part.display()))?;
        written += take as u64;
        downloaded.fetch_add(take as u64, Ordering::Relaxed);
        if written >= want {
            break;
        }
    }
    if written < want {
        downloaded.fetch_sub(written, Ordering::Relaxed);
        return Err(format!(
            "{name}: 接続が途中で切れました ({written}/{want} bytes)"
        ));
    }
    file.flush()
        .await
        .map_err(|e| format!("フラッシュに失敗: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_cover_file() {
        assert_eq!(plan_ranges(10, 4), vec![(0, 4), (4, 8), (8, 10)]);
        assert_eq!(plan_ranges(0, 4), vec![(0, 0)]);
        let size = 100 * 1024 * 1024;
        let ranges = plan_ranges(size, chunk_size_for(size));
        assert_eq!(ranges.first().unwrap().0, 0);
        assert_eq!(ranges.last().unwrap().1, size);
        for w in ranges.windows(2) {
            assert_eq!(w[0].1, w[1].0);
        }
    }

    /// Smoke check: download two small files (one LFS with SHA-256)
    /// from a real public repo into /tmp, then re-run (skip) and
    /// resume from a truncated .part. Run with: cargo test -- --ignored
    #[tokio::test]
    #[ignore]
    async fn smoke_download_small_repo() {
        use crate::classify::RepoFile;
        use crate::config::MemoryConfig;
        let dir = std::env::temp_dir().join(format!("hfdl-smoke-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entries = vec![
            PlanEntry {
                source: RepoFile {
                    path: "config.json".into(),
                    size: 807,
                    sha256: None,
                },
                dest: dir.join("config.json"),
                category: "常時".into(),
            },
            PlanEntry {
                source: RepoFile {
                    path: "model.safetensors".into(),
                    size: 453_864,
                    sha256: Some(
                        "8111d5afb0715dbf5a31396d31432cb56370ba23f6650a035ea0fc8a20b4e500".into(),
                    ),
                },
                dest: dir.join("model.safetensors"),
                category: "safetensors".into(),
            },
        ];
        let run = |entries: Vec<PlanEntry>| async move {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let client = crate::hf_api::make_client().unwrap();
            run_download(
                client,
                "hf-internal-testing/tiny-random-gpt2".into(),
                "main".into(),
                entries,
                MemoryConfig::default(),
                true,
                None,
                tx,
                Arc::new(AtomicBool::new(false)),
            )
            .await;
            let mut last = None;
            while let Ok(ev) = rx.try_recv() {
                last = Some(ev);
            }
            last
        };
        match run(entries.clone()).await {
            Some(DownloadEvent::Finished {
                downloaded_files: 2,
                skipped_files: 0,
            }) => {}
            other => panic!("first run: {other:?}"),
        }
        assert_eq!(
            std::fs::metadata(dir.join("model.safetensors"))
                .unwrap()
                .len(),
            453_864
        );
        // Second run: size+hash match -> both skipped.
        match run(entries.clone()).await {
            Some(DownloadEvent::Finished {
                downloaded_files: 0,
                skipped_files: 2,
            }) => {}
            other => panic!("second run: {other:?}"),
        }
        // Resume: truncated .part without metadata, dest removed.
        let full = std::fs::read(dir.join("model.safetensors")).unwrap();
        std::fs::remove_file(dir.join("model.safetensors")).unwrap();
        std::fs::write(dir.join("model.safetensors.part"), &full[..100_000]).unwrap();
        match run(vec![entries[1].clone()]).await {
            Some(DownloadEvent::Finished {
                downloaded_files: 1,
                skipped_files: 0,
            }) => {}
            other => panic!("resume run: {other:?}"),
        }
        assert_eq!(std::fs::read(dir.join("model.safetensors")).unwrap(), full);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sha256_known_value() {
        let dir = std::env::temp_dir().join(format!("hfdl-hash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.bin");
        std::fs::write(&path, b"abc").unwrap();
        let hash = sha256_of_file(&path, None).await.unwrap();
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
