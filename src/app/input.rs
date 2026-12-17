use super::{App, KeyCode, KeyEvent, KeyModifiers};
use crate::config::{parse_repo_input, Config};
use std::fs;
use std::io::{self, Write};

const LIMIT: usize = 20;

impl App {
    pub(super) fn load_history(&mut self) {
        let path = Config::default_path().with_file_name("history.txt");
        if let Ok(text) = fs::read_to_string(path) {
            self.history = text
                .lines()
                .filter_map(|line| parse_repo_input(line).ok().map(|(a, m)| format!("{a}/{m}")))
                .take(LIMIT)
                .collect();
        }
    }

    pub(super) fn remember_repo(&mut self) -> io::Result<()> {
        self.history_draft = None;
        let repo = format!("{}/{}", self.account, self.model);
        self.history.retain(|r| r != &repo);
        self.history.insert(0, repo);
        self.history.truncate(LIMIT);
        let path = Config::default_path().with_file_name("history.txt");
        fs::create_dir_all(path.parent().unwrap())?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(path)?
            .write_all(self.history.join("\n").as_bytes())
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
