use std::borrow::Cow;

use codeidx_protocol::{ToolError, ToolPayload};
use serde_json::Value;

/// compact TSV 单元格转义（全部 compact 输出面共用，唯一实现）。
///
/// 反斜杠、制表、回车、换行分别写成 `\\` `\t` `\r` `\n`，保证一条记录
/// 恰好一行、一个单元格不被拆列。无需转义时零拷贝返回原文。
pub(crate) fn tsv_cell(text: &str) -> Cow<'_, str> {
    if !text.contains(['\\', '\t', '\r', '\n']) {
        return Cow::Borrowed(text);
    }
    let mut escaped = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\t' => escaped.push_str("\\t"),
            '\r' => escaped.push_str("\\r"),
            '\n' => escaped.push_str("\\n"),
            _ => escaped.push(ch),
        }
    }
    Cow::Owned(escaped)
}

#[cfg(test)]
mod tests {
    use super::tsv_cell;

    #[test]
    fn tsv_cell_escapes_all_record_and_cell_separators() {
        let escaped = tsv_cell("a\\b\tc\rd\ne");
        assert_eq!(escaped, "a\\\\b\\tc\\rd\\ne");
        assert_eq!(escaped.lines().count(), 1);
        assert_eq!(escaped.split('\t').count(), 1);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputFormat {
    Compact,
    Json,
    Markdown,
}

impl OutputFormat {
    pub(crate) fn parse(args: &Value) -> Result<Self, ToolError> {
        match args.get("format") {
            None => Ok(Self::Compact),
            Some(v) => match v.as_str() {
                Some("compact") => Ok(Self::Compact),
                Some("json") => Ok(Self::Json),
                Some("md") => Ok(Self::Markdown),
                _ => Err(ToolError::new(
                    "invalid format: expected compact, json, or md",
                )),
            },
        }
    }
    pub(crate) fn render<T: serde::Serialize>(
        self,
        report: &T,
        compact: impl FnOnce() -> String,
    ) -> ToolPayload {
        match self {
            Self::Json => {
                ToolPayload::Json(serde_json::to_value(report).expect("report DTO serializes"))
            }
            Self::Compact | Self::Markdown => self.text(compact()),
        }
    }
    pub(crate) fn text(self, text: String) -> ToolPayload {
        if self != Self::Markdown {
            return ToolPayload::Text(text);
        }
        let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(3.max(longest + 1));
        let separator = if text.ends_with('\n') { "" } else { "\n" };
        ToolPayload::Text(format!("{fence}text\n{text}{separator}{fence}\n"))
    }
}
