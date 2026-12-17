use super::{App, KeyCode, KeyEvent, KeyModifiers};
use crate::config::{parse_repo_input, Config};
use std::fs;
use std::io::{self, Write};
use std::path::Path;

const LIMIT: usize = 20;

fn parse_history(text: &str) -> Vec<String> {
    let mut entries = Vec::new();
    for line in text.lines() {
        if let Ok((account, model)) = parse_repo_input(line) {
            let repo = format!("{account}/{model}");
            if !entries.contains(&repo) {
                entries.push(repo);
                if entries.len() == LIMIT {
                    break;
                }
            }
        }
    }
    entries
}

fn save_history(path: &Path, entries: &[String]) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    // Use the same filesystem so persistence replaces the old history atomically.
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(entries.join("\n").as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

impl App {
    pub(super) fn load_history(&mut self) {
        let path = Config::default_path().with_file_name("history.txt");
        if let Ok(text) = fs::read_to_string(path) {
            self.history = parse_history(&text);
        }
    }

    pub(super) fn remember_repo(&mut self) -> io::Result<()> {
        self.history_draft = None;
        let repo = format!("{}/{}", self.account, self.model);
        self.history.retain(|r| r != &repo);
        self.history.insert(0, repo);
        self.history.truncate(LIMIT);
        let path = Config::default_path().with_file_name("history.txt");
        save_history(&path, &self.history)
    }

    pub fn history_matches(&self) -> impl Iterator<Item = &String> {
        let text = self
            .history_draft
            .as_ref()
            .map_or(&self.repo_input, |(draft, _)| draft);
        let query = text.to_ascii_lowercase();
        self.history
            .iter()
            .filter(move |repo| repo.to_ascii_lowercase().contains(&query))
    }

    fn browse_history(&mut self, older: bool) {
        let index = match (&self.history_draft, older) {
            (None, false) => return,
            (None, true) => 0,
            (Some((_, i)), true) => i + 1,
            (Some((_, 0)), false) => {
                self.repo_input = self.history_draft.take().unwrap().0;
                self.cursor = self.repo_input.len();
                return;
            }
            (Some((_, i)), false) => i - 1,
        };
        let matched = self.history_matches().nth(index).cloned();
        if let Some(repo) = matched {
            self.history_draft
                .get_or_insert_with(|| (self.repo_input.clone(), 0))
                .1 = index;
            self.repo_input = repo;
            self.cursor = self.repo_input.len();
        }
    }

    pub(super) fn edit_repo(&mut self, key: KeyEvent) {
        if matches!(key.code, KeyCode::Up | KeyCode::Down) {
            self.browse_history(key.code == KeyCode::Up);
            return;
        }
        let text = &mut self.repo_input;
        let pos = self.cursor;
        let prev = text[..pos].char_indices().next_back().map_or(0, |(i, _)| i);
        let next = pos + text[pos..].chars().next().map_or(0, char::len_utf8);
        match key.code {
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = text.len(),
            KeyCode::Left => self.cursor = prev,
            KeyCode::Right => self.cursor = next,
            KeyCode::Backspace => {
                text.replace_range(prev..pos, "");
                self.cursor = prev;
            }
            KeyCode::Delete => text.replace_range(pos..next, ""),
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                text.clear();
                self.cursor = 0;
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                text.insert(pos, c);
                self.cursor += c.len_utf8();
            }
            _ => return,
        }
        self.history_draft = None;
        if !self.loading {
            self.status.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_deduplicates_normalized_ids_before_limiting() {
        let mut text = "invalid\norg/model\nhttps://huggingface.co/org/model?x=1\n".repeat(25);
        for i in 0..25 {
            text.push_str(&format!("other/model-{i}\n"));
        }
        let entries = parse_history(&text);
        assert_eq!(entries.len(), LIMIT);
        assert_eq!(entries[0], "org/model");
        assert_eq!(entries[1], "other/model-0");
        assert_eq!(entries.last().unwrap(), "other/model-18");
    }

    #[test]
    fn history_replaces_file_without_overwriting_old_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.txt");
        let old = dir.path().join("old");
        fs::write(&path, "org/old").unwrap();
        fs::hard_link(&path, &old).unwrap();
        save_history(&path, &["org/new".into(), "org/old".into()]).unwrap();
        assert_eq!(fs::read_to_string(&old).unwrap(), "org/old");
        assert_eq!(fs::read_to_string(&path).unwrap(), "org/new\norg/old");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
