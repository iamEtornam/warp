//! Renders the handoff file the next agent reads.

use std::fmt::Write as _;
use std::path::Path;

use chrono::{DateTime, Local};

use super::HandoffAgent;
use super::transcript::TranscriptDigest;

pub const MAX_GIT_STATUS_LINES: usize = 40;

pub struct HandoffDocument<'a> {
    pub from: HandoffAgent,
    pub to: HandoffAgent,
    pub project_path: &'a str,
    pub branch: Option<&'a str>,
    /// `git status --short` output; `None` outside a repository.
    pub git_status: Option<&'a str>,
    pub digest: &'a TranscriptDigest,
    pub transcript_path: Option<&'a Path>,
    /// Set when the digest only covers work since the previous agent resumed.
    pub covers_since: Option<DateTime<Local>>,
    pub created_at: DateTime<Local>,
}

/// `<YYYYMMDD-HHMMSS>-<from>-to-<to>.md`
pub fn file_name(created_at: DateTime<Local>, from: HandoffAgent, to: HandoffAgent) -> String {
    format!(
        "{}-{}-to-{}.md",
        created_at.format("%Y%m%d-%H%M%S"),
        from.program(),
        to.program()
    )
}

pub fn render(doc: &HandoffDocument) -> String {
    let mut out = String::new();
    let from = doc.from.display_name();
    // Writing to a `String` can't fail.
    let _ = writeln!(out, "# Handoff from {from} to {}", doc.to.display_name());
    let _ = writeln!(
        out,
        "\nWritten by Warp on {} when the user switched agents. It was generated from {from}'s \
         session log without a model call.",
        doc.created_at.format("%Y-%m-%d %H:%M")
    );
    if let Some(since) = doc.covers_since {
        let _ = writeln!(
            out,
            "It covers only what {from} did since it was resumed at {}.",
            since.format("%Y-%m-%d %H:%M")
        );
    }

    let _ = writeln!(out, "\n## Project\n");
    let _ = writeln!(out, "- Path: `{}`", doc.project_path);
    if let Some(branch) = doc.branch {
        let _ = writeln!(out, "- Branch: `{branch}`");
    }

    if let Some(status) = doc.git_status {
        let _ = writeln!(out, "\n## Git status\n");
        let lines: Vec<&str> = status.lines().filter(|line| !line.is_empty()).collect();
        if lines.is_empty() {
            let _ = writeln!(out, "Clean working tree.");
        } else {
            let shown = &lines[..lines.len().min(MAX_GIT_STATUS_LINES)];
            push_code_block(&mut out, &shown.join("\n"));
            if lines.len() > shown.len() {
                let _ = writeln!(out, "\n…and {} more.", lines.len() - shown.len());
            }
        }
    }

    let digest = doc.digest;
    let _ = writeln!(out, "\n## Recent user prompts\n");
    if digest.user_prompts.is_empty() {
        let _ = writeln!(out, "None found.");
    }
    for (index, prompt) in digest.user_prompts.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let _ = writeln!(out, "{}.", index + 1);
        push_quote(&mut out, prompt);
    }

    let _ = writeln!(out, "\n## {from}'s last reply\n");
    match &digest.last_assistant_text {
        Some(text) => push_quote(&mut out, text),
        None => {
            let _ = writeln!(out, "None found.");
        }
    }

    let _ = writeln!(out, "\n## Files edited\n");
    if digest.edited_files.is_empty() {
        let _ = writeln!(out, "None found.");
    }
    for file in &digest.edited_files {
        let _ = writeln!(out, "- `{}`", relative_to(file, doc.project_path));
    }

    let _ = writeln!(out, "\n## Last shell commands\n");
    if digest.shell_commands.is_empty() {
        let _ = writeln!(out, "None found.");
    } else {
        push_code_block(&mut out, &digest.shell_commands.join("\n"));
    }

    let _ = writeln!(out, "\n## Full transcript\n");
    match doc.transcript_path {
        Some(path) => {
            let _ = writeln!(
                out,
                "`{}`\n\nYou may read it for more detail. It is JSON Lines and can be large, so \
                 search it rather than reading it whole.",
                path.display()
            );
        }
        None => {
            let _ = writeln!(out, "Not found.");
        }
    }
    if digest.truncated {
        let _ = writeln!(
            out,
            "\nThis summary was built from the end of the transcript only."
        );
    }
    out
}

fn push_quote(out: &mut String, text: &str) {
    for line in text.lines() {
        if line.is_empty() {
            out.push_str(">\n");
        } else {
            let _ = writeln!(out, "> {line}");
        }
    }
}

/// A fence longer than any backtick run inside `content`.
fn push_code_block(out: &mut String, content: &str) {
    let longest_run = content.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest_run.max(2) + 1);
    let _ = writeln!(out, "{fence}\n{content}\n{fence}");
}

fn relative_to<'a>(path: &'a str, project: &str) -> &'a str {
    let project = project.trim_end_matches('/');
    path.strip_prefix(project)
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(path)
}

#[cfg(test)]
#[path = "document_tests.rs"]
mod tests;
