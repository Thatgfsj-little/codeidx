//! File-grouped compact text for search_code.

use std::collections::HashMap;

use codeidx_protocol::tools::{SearchHit, SearchMode};

pub(crate) struct SearchMeta<'a> {
    pub(crate) mode: SearchMode,
    pub(crate) elapsed_ms: u64,
    pub(crate) degraded: bool,
    pub(crate) degraded_reason: &'a str,
    pub(crate) total_candidates: u64,
    pub(crate) truncated_snippets: usize,
    pub(crate) rank_offset: usize,
    pub(crate) dedup_lines: bool,
    pub(crate) next_offset: Option<usize>,
}

/// Render hits supplied in engine rank order. Each file has a single header,
/// and each row contains rank, line range, score, symbol and snippet (tab-separated).
/// String fields use JSON string escaping, and an absent symbol is null.
///
/// Pack a prefix in rank order before emitting the groups, so a later hit in
/// an already visible file cannot displace an earlier hit in a new file.
/// The budget is ceil(final body UTF-8 bytes / 4), excluding the metadata line.
pub(crate) fn render_search(
    hits: &[SearchHit],
    token_budget: usize,
    meta: SearchMeta<'_>,
) -> String {
    let mut group_indices: HashMap<&str, usize> = HashMap::new();
    let mut previous: HashMap<(&str, &str), (usize, usize)> = HashMap::new();
    let mut groups: Vec<String> = Vec::new();
    let mut body_bytes = 0usize;
    let mut shown_count = 0usize;

    for (index, hit) in hits.iter().enumerate() {
        let rank = index + 1 + meta.rank_offset;
        let file = hit.file.as_str();
        let group_index = group_indices.get(file).copied();
        let header = group_index
            .is_none()
            .then(|| format!("@{}\n", json_text(file)));
        let symbol = hit
            .symbol
            .as_deref()
            .map_or_else(|| "null".to_owned(), json_text);
        let snippet = if meta.dedup_lines {
            encode_snippet(file, &hit.snippet, &previous)
        } else {
            json_text(&hit.snippet)
        };
        let row = format!(
            "{rank}\t{}-{}\t{:.2}\t{symbol}\t{snippet}\n",
            hit.start_line, hit.end_line, hit.score
        );
        let next_bytes = body_bytes + header.as_ref().map_or(0, String::len) + row.len();
        if next_bytes.div_ceil(4) > token_budget {
            break;
        }

        if meta.dedup_lines {
            for (line, text) in hit.snippet.split('\n').enumerate() {
                previous.entry((file, text)).or_insert((rank, line + 1));
            }
        }
        if let Some(group_index) = group_index {
            groups[group_index].push_str(&row);
        } else {
            group_indices.insert(file, groups.len());
            let mut group = header.expect("a new file has a header");
            group.push_str(&row);
            groups.push(group);
        }
        shown_count += 1;
        body_bytes = next_bytes;
    }

    let mode = match meta.mode {
        SearchMode::Keyword => "keyword",
        SearchMode::Vector => "vector",
        SearchMode::Hybrid => "hybrid",
    };
    let next_offset = if shown_count > 0
        && (shown_count < hits.len() || meta.next_offset.is_some())
        && meta.rank_offset + shown_count <= 1000
    {
        Some(meta.rank_offset + shown_count)
    } else {
        None
    };
    let truncated_hits =
        hits.len() - shown_count + usize::from(next_offset.is_some() && shown_count == hits.len());
    let mut out = format!(
        "# search hits={shown_count} truncated_hits={truncated_hits} tokens≈{}/budget={token_budget} mode={mode} elapsed_ms={} degraded={} total_candidates={} degraded_reason={} evidence=snippets_not_definitions\n",
        body_bytes.div_ceil(4),
        meta.elapsed_ms,
        u8::from(meta.degraded),
        meta.total_candidates,
        json_text(meta.degraded_reason)
    );
    if meta.truncated_snippets != 0 || next_offset.is_some() {
        out.pop();
        if meta.truncated_snippets != 0 {
            out.push_str(&format!(" truncated_snippets={}", meta.truncated_snippets));
        }
        if next_offset.is_some() {
            out.push_str(&format!(" next_offset={}", next_offset.unwrap()));
        }
        out.push('\n');
    }
    out.reserve(body_bytes);
    for group in groups {
        out.push_str(&group);
    }
    out
}

fn encode_snippet(
    file: &str,
    snippet: &str,
    previous: &HashMap<(&str, &str), (usize, usize)>,
) -> String {
    let literal = json_text(snippet);
    let mut changed = false;
    let encoded = snippet
        .split('\n')
        .map(|line| {
            if let Some((rank, line_no)) = previous.get(&(file, line)) {
                let reference = format!("~ref:{rank}:{line_no}");
                if reference.len() < json_text(line).len() {
                    changed = true;
                    return reference;
                }
            }
            if line.starts_with('~') {
                changed = true;
                format!("~{line}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    if changed && json_text(&encoded).len() < literal.len() {
        json_text(&encoded)
    } else {
        literal
    }
}
fn json_text(value: &str) -> String {
    serde_json::to_string(value).expect("strings serialize to JSON")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(file: &str, snippet: &str) -> SearchHit {
        SearchHit {
            file: file.into(),
            symbol: None,
            start_line: 11,
            end_line: 13,
            score: 0.125,
            snippet: snippet.into(),
        }
    }

    fn meta() -> SearchMeta<'static> {
        SearchMeta {
            mode: SearchMode::Keyword,
            elapsed_ms: 3,
            degraded: false,
            degraded_reason: "",
            total_candidates: 17,
            truncated_snippets: 0,
            rank_offset: 0,
            dedup_lines: false,
            next_offset: None,
        }
    }

    #[test]
    fn groups_interleaved_hits_by_first_appearance_and_preserves_global_ranks() {
        let mut hits = [hit("z.py", "one"), hit("a.rs", "two"), hit("z.py", "three")];
        hits[1].symbol = Some("two".into());
        let out = render_search(&hits, 200, meta());
        let (header, body) = out.split_once('\n').unwrap();
        assert!(header.starts_with("# search hits=3 truncated_hits=0"));
        assert_eq!(
            body,
            concat!(
                "@\"z.py\"\n",
                "1\t11-13\t0.12\tnull\t\"one\"\n",
                "3\t11-13\t0.12\tnull\t\"three\"\n",
                "@\"a.rs\"\n",
                "2\t11-13\t0.12\t\"two\"\t\"two\"\n"
            )
        );
    }

    #[test]
    fn exposes_next_offset_when_budget_truncates_page() {
        let hits = [hit("a.rs", "one"), hit("b.rs", &"large".repeat(50))];
        let first = render_search(
            &hits,
            20,
            SearchMeta {
                next_offset: Some(2),
                ..meta()
            },
        );
        assert!(first.contains("next_offset=1"), "{first}");
    }

    #[test]
    fn compactly_reuses_duplicate_lines_only_within_the_same_file() {
        let hits = [
            hit(
                "src/a.rs",
                "this is a long repeated line that should be worth referencing\nfirst",
            ),
            hit(
                "src/a.rs",
                "this is a long repeated line that should be worth referencing\nsecond",
            ),
            hit(
                "src/b.rs",
                "this is a long repeated line that should be worth referencing\nthird",
            ),
        ];
        let plain = render_search(&hits, 100, meta());
        assert!(!plain.contains("$ref"));
        let out = render_search(
            &hits,
            100,
            SearchMeta {
                dedup_lines: true,
                ..meta()
            },
        );
        assert!(out.contains("~ref:1:1"), "{out}");
        let row = out.lines().find(|line| line.starts_with("2\t")).unwrap();
        let decoded: String = serde_json::from_str(row.split('\t').nth(4).unwrap()).unwrap();
        assert!(decoded.contains("~ref:1:1"));
        assert!(
            out.contains(
                r#""this is a long repeated line that should be worth referencing\nthird"#
            ),
            "{out}"
        );
        assert!(out.contains("3\t11-13"), "global rank kept: {out}");
    }

    #[test]
    fn round_trips_source_whitespace_and_field_delimiters() {
        let path = "sub\tdir/a\n\"file\".py";
        let symbol = "a\tb\n";
        let snippet = "\tif ok:\r\n\r\n    f('\\n')  \n\n";
        let mut entry = hit(path, snippet);
        entry.symbol = Some(symbol.into());
        let out = render_search(&[entry], 200, meta());
        let mut lines = out.lines().skip(1);
        let path_field = lines.next().unwrap().strip_prefix("@").unwrap();
        let columns: Vec<_> = lines.next().unwrap().split('\t').collect();
        assert_eq!(columns.len(), 5);
        for (field, expected) in [
            (path_field, path),
            (columns[3], symbol),
            (columns[4], snippet),
        ] {
            assert_eq!(serde_json::from_str::<String>(field).unwrap(), expected);
        }
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn budgets_rendered_utf8_path_and_snippet_and_keeps_a_ranked_prefix() {
        let first = hit("共享.py", "    一\n\n\t二");
        let second = hit(&"深".repeat(40), "second");
        let third = hit("共享.py", "third");
        let same_file = render_search(&[first.clone(), third.clone()], 200, meta());
        let (_, body) = same_file.split_once('\n').unwrap();
        let budget = body.len().div_ceil(4);
        assert_ne!(budget, body.chars().count().div_ceil(4));
        assert!(same_file.contains(&format!("tokens≈{budget}/budget=200")));
        assert_eq!(
            render_search(&[first.clone(), third.clone()], budget, meta())
                .split_once('\n')
                .unwrap()
                .1,
            body
        );
        let below = render_search(&[first.clone(), third.clone()], budget - 1, meta());
        assert!(below.starts_with("# search hits=1 truncated_hits=1"));

        let out = render_search(&[first, second, third], budget, meta());
        assert!(out.starts_with("# search hits=1 truncated_hits=2"));
        assert_eq!(out.lines().count(), 3);
        assert!(!out.contains("second"));
        assert!(!out.contains("third"));
    }

    #[test]
    fn emits_metadata_when_no_hit_fits_or_no_hits_exist() {
        let degraded = || SearchMeta {
            degraded: true,
            degraded_reason: "model init failed:\n\"test\"",
            ..meta()
        };
        let over_budget = render_search(&[hit("a.rs", &"x".repeat(1000))], 200, degraded());
        let empty = render_search(&[], 200, degraded());
        assert_eq!(
            over_budget,
            "# search hits=0 truncated_hits=1 tokens≈0/budget=200 mode=keyword elapsed_ms=3 degraded=1 total_candidates=17 degraded_reason=\"model init failed:\\n\\\"test\\\"\" evidence=snippets_not_definitions\n"
        );
        assert_eq!(
            empty,
            over_budget.replace("truncated_hits=1", "truncated_hits=0")
        );
    }
}
