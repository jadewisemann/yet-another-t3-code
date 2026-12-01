//! A small Markdown reader for agent messages: paragraphs, headings, lists, quotes and
//! fenced code blocks, with inline code, bold and links. It covers what agents write; tables
//! and HTML show as their text.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, Inline),
    Paragraph(Inline),
    /// One list item; `marker` is "•" or the item's number ("3.").
    Item {
        marker: String,
        depth: usize,
        text: Inline,
    },
    Quote(Inline),
    Code {
        language: String,
        text: String,
    },
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Span {
    Code,
    Bold,
    Link,
}

/// Text without its Markdown marks, and the ranges the marks styled.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub spans: Vec<(Range<usize>, Span)>,
}

pub fn inline(source: &str) -> Inline {
    let mut out = Inline::default();
    let mut rest = source;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
        {
            let start = out.text.len();
            out.text.push_str(&after[..end]);
            out.spans.push((start..out.text.len(), Span::Code));
            rest = &after[end + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            let inner = inline(&after[..end]);
            let start = out.text.len();
            out.text.push_str(&inner.text);
            out.spans.push((start..out.text.len(), Span::Bold));
            out.spans.extend(
                inner
                    .spans
                    .into_iter()
                    .map(|(r, s)| (r.start + start..r.end + start, s)),
            );
            rest = &after[end + 2..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('[')
            && let Some(close) = after.find("](")
            && let Some(end) = after[close + 2..].find(')')
            && !after[..close].contains('\n')
        {
            let start = out.text.len();
            out.text.push_str(&after[..close]);
            out.spans.push((start..out.text.len(), Span::Link));
            rest = &after[close + 2 + end + 1..];
            continue;
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.text.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

fn list_marker(line: &str) -> Option<(String, &str)> {
    if let Some(rest) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        return Some(("•".into(), rest));
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits < 4 {
        let rest = &line[digits..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((format!("{}.", &line[..digits]), rest));
        }
    }
    None
}

pub fn parse(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let flush = |paragraph: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(inline(&paragraph.join("\n"))));
            paragraph.clear();
        }
    };
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(fence) = trimmed
            .strip_prefix("```")
            .or_else(|| trimmed.strip_prefix("~~~"))
        {
            flush(&mut paragraph, &mut blocks);
            let marker = &trimmed[..3];
            let mut code = Vec::new();
            for line in lines.by_ref() {
                if line.trim_start().starts_with(marker) {
                    break;
                }
                code.push(line);
            }
            blocks.push(Block::Code {
                language: fence.trim().to_string(),
                text: code.join("\n"),
            });
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(
                hashes as u8,
                inline(trimmed[hashes..].trim()),
            ));
            continue;
        }
        if matches!(trimmed, "---" | "***" | "___") {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Rule);
            continue;
        }
        if let Some((marker, rest)) = list_marker(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Item {
                marker,
                depth: indent / 2,
                text: inline(rest),
            });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Quote(inline(rest.trim_start())));
            continue;
        }
        // A line indented under a list item continues it.
        if paragraph.is_empty()
            && indent >= 2
            && let Some(Block::Item { text, .. }) = blocks.last_mut()
        {
            let more = inline(trimmed);
            let start = text.text.len() + 1;
            text.text.push(' ');
            text.text.push_str(&more.text);
            text.spans.extend(
                more.spans
                    .into_iter()
                    .map(|(r, s)| (r.start + start..r.end + start, s)),
            );
            continue;
        }
        paragraph.push(trimmed);
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_inline_marks() {
        let i = inline("Run `cargo test` and **check [the PR](https://x)** now");
        assert_eq!(i.text, "Run cargo test and check the PR now");
        assert_eq!(i.spans[0], (4..14, Span::Code));
        assert!(i.spans.contains(&(19..31, Span::Bold)));
        assert!(i.spans.contains(&(25..31, Span::Link)));
        assert_eq!(inline("a ` b").text, "a ` b");
    }

    #[test]
    fn reads_blocks() {
        let blocks = parse(
            "# Title\n\nSome text\nmore.\n\n- one\n  continued\n2. two\n\n```rust\nfn x() {}\n```\n> quoted",
        );
        assert_eq!(blocks.len(), 6);
        assert!(matches!(&blocks[0], Block::Heading(1, t) if t.text == "Title"));
        assert!(matches!(&blocks[1], Block::Paragraph(t) if t.text == "Some text\nmore."));
        assert!(
            matches!(&blocks[2], Block::Item { marker, text, .. } if marker == "•" && text.text == "one continued")
        );
        assert!(matches!(&blocks[3], Block::Item { marker, .. } if marker == "2."));
        assert!(
            matches!(&blocks[4], Block::Code { language, text } if language == "rust" && text == "fn x() {}")
        );
        assert!(matches!(&blocks[5], Block::Quote(t) if t.text == "quoted"));
    }
}
