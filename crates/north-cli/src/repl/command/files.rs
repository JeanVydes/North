//! Bounded workspace `@file` mention discovery inspired by `CommandCode` CLI.

use super::Suggestion;
use std::collections::VecDeque;
use std::fs;
use std::path::Path;

const MAX_DEPTH: usize = 5;
const MAX_SCANNED: usize = 400;
const MAX_RESULTS: usize = 12;

/// Detects an active `@query` mention ending at `cursor` byte offset.
///
/// Returns `(at_byte_start, query_without_at)` when `cursor` sits at the end of a
/// whitespace-delimited token starting with `@`.
#[must_use]
pub fn active_at_mention(input: &str, cursor: usize) -> Option<(usize, &str)> {
    let safe_cursor = cursor.min(input.len());
    let head = input.get(..safe_cursor)?;
    let start = head
        .rfind(char::is_whitespace)
        .map_or(0, |pos| pos.saturating_add(1));
    let token = head.get(start..)?;
    let query = token.strip_prefix('@')?;
    if query.chars().any(char::is_whitespace) {
        return None;
    }
    Some((start, query))
}

/// Returns up to [`MAX_RESULTS`] workspace file suggestions matching `query`.
///
/// Performs a bounded breadth-first walk skipping `.git`, `target`, `node_modules`,
/// `dist`, `build`, and hidden dot-directories (except `.github`).
#[must_use]
pub fn suggest_workspace_files(query: &str, root: &Path) -> Vec<Suggestion> {
    let needle = query.trim().to_ascii_lowercase();
    let mut queue = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0usize));

    let mut scanned = 0usize;
    let mut prefix_hits = Vec::new();
    let mut sub_hits = Vec::new();

    while let Some((dir, depth)) = queue.pop_front() {
        if scanned >= MAX_SCANNED {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<_> = entries.filter_map(Result::ok).collect();
        children.sort_by_key(fs::DirEntry::file_name);

        for entry in children {
            if scanned >= MAX_SCANNED {
                break;
            }
            scanned = scanned.saturating_add(1);
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if depth < MAX_DEPTH && should_descend(&name_str) {
                    queue.push_back((path, depth.saturating_add(1)));
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Ok(rel_path) = path.strip_prefix(root) else {
                continue;
            };
            let rel = rel_path.to_string_lossy().replace('\\', "/");
            let lower = rel.to_ascii_lowercase();
            let base = name_str.to_ascii_lowercase();
            if needle.is_empty() || lower.starts_with(&needle) || base.starts_with(&needle) {
                prefix_hits.push(rel);
            } else if lower.contains(&needle) {
                sub_hits.push(rel);
            }
        }
    }

    prefix_hits.sort();
    sub_hits.sort();
    prefix_hits
        .into_iter()
        .chain(sub_hits)
        .take(MAX_RESULTS)
        .map(|rel| Suggestion {
            value: format!("@{rel}"),
            detail: "file".to_owned(),
        })
        .collect()
}

fn should_descend(name: &str) -> bool {
    if matches!(name, ".git" | "target" | "node_modules" | "dist" | "build") {
        return false;
    }
    if name.starts_with('.') && name != ".github" {
        return false;
    }
    true
}
