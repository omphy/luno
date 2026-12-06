use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub const NONE: Span = Span { start: 0, end: 0 };

    pub fn new(start: usize, end: usize) -> Self {
        Self { start: start as u32, end: end as u32 }
    }

    pub fn is_none(&self) -> bool {
        self.start == self.end
    }
}

/// A source file: what spans point into.
#[derive(Debug)]
pub struct Source {
    pub name: String,
    pub text: String,
}

impl Source {
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Arc<Self> {
        Arc::new(Self { name: name.into(), text: text.into() })
    }
}

/// Where a runtime error happened, with the text it happened in.
#[derive(Debug, Clone)]
pub struct ErrorLocation {
    pub span: Span,
    pub source: Arc<Source>,
}

impl ErrorLocation {
    pub fn render(&self, message: &str) -> String {
        render(message, self.span, &self.source.text, &self.source.name)
    }

    pub fn line_col(&self) -> (usize, usize) {
        let text = &self.source.text;
        let start = (self.span.start as usize).min(text.len());
        let line = text[..start].matches('\n').count() + 1;
        let col = text[..start].rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        (line, col)
    }
}

pub fn render(message: &str, span: Span, source: &str, file: &str) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let start = (span.start as usize).min(source.len());

    let line_idx = source[..start].matches('\n').count();
    let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
    let Some(line) = lines.get(line_idx) else { return message.to_string() };

    // Only underline the part of the span that's on the first line
    let end = (span.end as usize).min(line_start + line.len()).max(start);

    // Tabs would throw the carets off, so show them as 4 spaces
    let show = |s: &str| s.replace('\t', "    ");
    let col = source[line_start..start].chars().count() + 1;
    let pad = show(&source[line_start..start]).chars().count();
    let width = show(&source[start..end]).chars().count().max(1);

    let first = line_idx.saturating_sub(1);
    let last = (line_idx + 1).min(lines.len() - 1);
    let gutter = (last + 1).to_string().len();

    let mut out = vec![message.to_string(), format!("--> {file}:{}:{col}", line_idx + 1)];
    for i in first..=last {
        out.push(format!("{:>gutter$} | {}", i + 1, show(lines[i])));
        if i == line_idx {
            out.push(format!("{:gutter$} | {}{} here", "", " ".repeat(pad), "^".repeat(width)));
        }
    }
    out.join("\n")
}