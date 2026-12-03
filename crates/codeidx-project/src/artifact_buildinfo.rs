//! Go buildinfo 字节解析：只认 Go 1.18+ 的"内联字符串"新格式。
//!
//! 设计边界（必须如实呈现，不得夸大）：
//! - 本模块只做纯字节解析，不执行产物、不调用 go 工具链、不联网；
//! - 魔数 `\xff Go buildinf:` 由 Go 链接器按 16 字节对齐写入 `.go.buildinfo`，
//!   因此只在 16 字节对齐位置匹配，避免把数据段里的同样字节当成段头；
//! - 旧格式（flags&2==0，字符串以目标指针形式存放）需要重定位与段表才能解，
//!   本模块不支持，如实返回 [`LEGACY_NOTE`] 而不是猜；
//! - 所有长度前缀都与缓冲区剩余长度核对，截断 / 畸形数据只会得到
//!   `found=false` + 说明，绝不 panic、不越界、不按畸形长度分配内存。

use codeidx_protocol::tools::GoBuildInfo;

/// 链接器写入的段头魔数（14 字节）。
pub const BUILDINFO_MAGIC: &[u8; 14] = b"\xff Go buildinf:";

/// 魔数对齐粒度（链接器保证 16 字节对齐）。
pub const MAGIC_ALIGN: usize = 16;

/// 新格式字符串区相对魔数起点的偏移。
const STRINGS_OFFSET: usize = 32;

/// flags 的"内联字符串"位：置位即 Go 1.18+ 新格式。
const FLAG_INLINE_STRINGS: u8 = 0x2;

/// modinfo 前后哨兵长度（Go 侧各 16 字节）。
const SENTINEL: usize = 16;

/// 单个长度前缀字符串的容忍上限（64 MiB）：超过即判畸形，不分配、不读取。
pub const MAX_STRING_LEN: u64 = 64 * 1024 * 1024;

/// 旧格式提示文本（黑盒与单测共用的事实来源）。
pub const LEGACY_NOTE: &str = "legacy buildinfo format not supported";

/// 解析结果：DTO 恒有值，notes 解释"为什么没读到"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfoParse {
    /// 解析出的 buildinfo；失败时为 [`GoBuildInfo::default`]（found=false）。
    pub info: GoBuildInfo,
    /// 解析过程中的如实说明（旧格式、截断、长度越界等）。
    pub notes: Vec<String>,
}

impl BuildInfoParse {
    /// 构造一个"没读到"的结果。
    fn not_found(note: Option<String>) -> Self {
        Self {
            info: GoBuildInfo::default(),
            notes: note.into_iter().collect(),
        }
    }
}

/// 在缓冲区里按 16 字节对齐查找魔数，返回相对本缓冲区起点的偏移。
///
/// `base` 是本缓冲区首字节在整个文件中的绝对偏移，用于判断对齐；
/// 流式扫描时按块调用，块间需保留 13 字节重叠以兼容跨块魔数。
pub fn find_magic(buf: &[u8], base: u64) -> Option<usize> {
    let magic = &BUILDINFO_MAGIC[..];
    if buf.len() < magic.len() {
        return None;
    }
    // 第一个满足 (base + i) % 16 == 0 的 i。
    let first = (MAGIC_ALIGN as u64 - base % MAGIC_ALIGN as u64) % MAGIC_ALIGN as u64;
    let first = first as usize;
    let aligned = buf.get(first..)?;
    aligned
        .windows(magic.len())
        .step_by(MAGIC_ALIGN)
        .position(|window| window == magic)
        .and_then(|i| i.checked_mul(MAGIC_ALIGN)?.checked_add(first))
}

/// 解码 uvarint（protobuf 变长整数）。
///
/// 返回 (值, 消耗字节数)；超过 10 字节或数据不足一律 None（视为畸形）。
pub fn uvarint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut value: u64 = 0;
    let mut shift: u32 = 0;
    for (i, &byte) in buf.iter().enumerate() {
        if i == 10 {
            return None;
        }
        if byte < 0x80 {
            if i == 9 && byte > 1 {
                return None;
            }
            value |= (byte as u64).checked_shl(shift)?;
            return Some((value, i + 1));
        }
        value |= ((byte & 0x7f) as u64).checked_shl(shift)?;
        shift += 7;
    }
    None
}

/// 读取一个长度前缀字符串，返回 (字节切片, 整体消耗)。
fn lp_string(buf: &[u8]) -> Result<(&[u8], usize), String> {
    let (len, used) = uvarint(buf).ok_or_else(|| "malformed length prefix".to_owned())?;
    if len > MAX_STRING_LEN {
        return Err(format!(
            "length prefix {len} exceeds {MAX_STRING_LEN} byte cap"
        ));
    }
    let len = len as usize;
    let end = used
        .checked_add(len)
        .ok_or_else(|| "length prefix overflow".to_owned())?;
    if end > buf.len() {
        return Err(format!(
            "truncated string: need {end} bytes, buffer has {}",
            buf.len()
        ));
    }
    Ok((&buf[used..end], end))
}

/// 剥掉 modinfo 的前后 16 字节哨兵（Go 侧 `\n` 结尾判据）。
fn strip_sentinels(raw: &[u8]) -> &[u8] {
    if raw.len() > 2 * SENTINEL && raw[raw.len() - SENTINEL - 1] == b'\n' {
        &raw[SENTINEL..raw.len() - SENTINEL]
    } else {
        raw
    }
}

/// 解析魔数开始的缓冲区（`buf[0]` 必须是魔数首字节）。
///
/// 传入的缓冲区可以只是文件的一个窗口；窗口不足时按截断如实报告。
pub fn parse_at_magic(buf: &[u8]) -> BuildInfoParse {
    if buf.len() < MAGIC_ALIGN || buf[..BUILDINFO_MAGIC.len()] != BUILDINFO_MAGIC[..] {
        return BuildInfoParse::not_found(Some("buildinfo header truncated".into()));
    }
    let flags = buf[15];
    if flags & FLAG_INLINE_STRINGS == 0 {
        return BuildInfoParse::not_found(Some(LEGACY_NOTE.to_owned()));
    }
    if buf.len() <= STRINGS_OFFSET {
        return BuildInfoParse::not_found(Some("buildinfo truncated before inline strings".into()));
    }
    let rest = &buf[STRINGS_OFFSET..];
    let (version, used) = match lp_string(rest) {
        Ok(pair) => pair,
        Err(reason) => {
            return BuildInfoParse::not_found(Some(format!("go version string: {reason}")));
        }
    };
    let mut notes = Vec::new();
    let mut info = GoBuildInfo {
        found: true,
        go_version: lossy(version),
        ..GoBuildInfo::default()
    };
    match lp_string(&rest[used..]) {
        Ok((raw, _)) => {
            let raw = strip_sentinels(raw);
            apply_modinfo(&mut info, raw);
            let text = String::from_utf8_lossy(raw);
            let revisions: Vec<_> = text
                .lines()
                .filter_map(|line| line.strip_prefix("build\tvcs.revision="))
                .collect();
            if revisions.len() > 1 || revisions.iter().any(|revision| !valid_revision(revision)) {
                info.vcs_revision.clear();
                notes.push("invalid or duplicate vcs.revision setting; revision ignored".into());
            }
        }
        Err(reason) => notes.push(format!("modinfo string: {reason}")),
    }
    BuildInfoParse { info, notes }
}

/// 非 UTF-8 字节不丢弃也不 panic：按 lossy 转换并裁掉首尾空白。
fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

fn valid_revision(revision: &str) -> bool {
    revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 按行解析 modinfo：path / mod / dep / build 四类行。
fn apply_modinfo(info: &mut GoBuildInfo, modinfo: &[u8]) {
    let text = String::from_utf8_lossy(modinfo);
    for line in text.lines() {
        let mut cols = line.split('\t');
        match cols.next() {
            Some("path") => {
                info.main_path = cols.next().unwrap_or_default().trim().to_owned();
            }
            Some("mod") => {
                let _path = cols.next().unwrap_or_default();
                info.main_version = cols.next().unwrap_or_default().trim().to_owned();
            }
            Some("dep") | Some("=>") => info.deps_count += 1,
            Some("build") => {
                info.settings_count += 1;
                let setting = cols.next().unwrap_or_default();
                let Some((key, value)) = setting.split_once('=') else {
                    continue;
                };
                match key {
                    "vcs" => info.vcs = value.trim().to_owned(),
                    "vcs.revision" => {
                        let revision = value.trim();
                        if valid_revision(revision) {
                            info.vcs_revision = revision.to_owned();
                        } else {
                            info.vcs_revision.clear();
                        }
                    }
                    "vcs.time" => info.vcs_time = value.trim().to_owned(),
                    "vcs.modified" => info.vcs_modified = value.trim().to_owned(),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造一个新格式 buildinfo 段（含哨兵），供合成字节单测复用。
    pub(crate) fn synth(go_version: &str, modinfo: &str) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&BUILDINFO_MAGIC[..]);
        out.push(8); // ptrSize
        out.push(FLAG_INLINE_STRINGS); // flags
        out.extend_from_slice(&[0u8; 16]); // 新格式保留区
        push_lp(&mut out, go_version.as_bytes());
        let mut raw = vec![0xaa; SENTINEL];
        raw.extend_from_slice(modinfo.as_bytes());
        raw.extend_from_slice(&[0xbb; SENTINEL]);
        push_lp(&mut out, &raw);
        out
    }

    fn push_lp(out: &mut Vec<u8>, data: &[u8]) {
        let mut len = data.len() as u64;
        while len >= 0x80 {
            out.push((len as u8) | 0x80);
            len >>= 7;
        }
        out.push(len as u8);
        out.extend_from_slice(data);
    }

    const MODINFO: &str = "path\tgithub.com/acc/new-api\nmod\tgithub.com/acc/new-api\tv0.0.0-20261202165333-a2e28b4283c8\t\ndep\tgithub.com/x/y\tv1.2.3\th1:zzz\nbuild\t-trimpath=true\nbuild\tvcs=git\nbuild\tvcs.revision=a2e28b4283c887ed676cfd81fdb8ab17306d2d82\nbuild\tvcs.time=2026-12-02T16:53:33Z\nbuild\tvcs.modified=false\n";

    #[test]
    fn parses_new_format_with_sentinels() {
        let parse = parse_at_magic(&synth("go1.26.10", MODINFO));
        assert!(parse.notes.is_empty(), "{:?}", parse.notes);
        let info = parse.info;
        assert!(info.found);
        assert_eq!(info.go_version, "go1.26.10");
        assert_eq!(info.main_path, "github.com/acc/new-api");
        assert_eq!(info.main_version, "v0.0.0-20261202165333-a2e28b4283c8");
        assert_eq!(info.vcs, "git");
        assert_eq!(
            info.vcs_revision,
            "a2e28b4283c887ed676cfd81fdb8ab17306d2d82"
        );
        assert_eq!(info.vcs_time, "2026-12-02T16:53:33Z");
        assert_eq!(info.vcs_modified, "false");
        assert_eq!(info.settings_count, 5);
        assert_eq!(info.deps_count, 1);
    }

    #[test]
    fn truncated_segment_reports_instead_of_panicking() {
        let full = synth("go1.26.10", MODINFO);
        for cut in [10usize, 16, 31, 33, 40, 60] {
            let parse = parse_at_magic(&full[..cut.min(full.len())]);
            assert!(!parse.notes.is_empty(), "cut {cut} must explain itself");
            if cut < 40 {
                assert!(!parse.info.found, "cut {cut} must not claim success");
            }
        }
        // 只截断 modinfo：go version 已读到，但 modinfo 必须如实报告截断。
        let parse = parse_at_magic(&full[..full.len() - 32]);
        assert!(parse.info.found);
        assert_eq!(parse.info.vcs_revision, "");
        assert!(parse.notes.iter().any(|n| n.contains("truncated string")));
    }

    #[test]
    fn oversized_length_prefix_is_rejected_without_allocating() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&BUILDINFO_MAGIC[..]);
        buf.push(8);
        buf.push(FLAG_INLINE_STRINGS);
        buf.extend_from_slice(&[0u8; 16]);
        // 0xffffffff 字节的长度前缀，缓冲区只有几十字节。
        buf.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0x0f]);
        buf.extend_from_slice(b"short");
        let parse = parse_at_magic(&buf);
        assert!(!parse.info.found);
        assert!(
            parse.notes[0].contains("exceeds") || parse.notes[0].contains("truncated"),
            "{:?}",
            parse.notes
        );
    }

    #[test]
    fn legacy_pointer_format_is_reported_unsupported() {
        let mut buf = synth("go1.17", MODINFO);
        buf[15] = 0; // 清掉 inline-strings 位
        let parse = parse_at_magic(&buf);
        assert!(!parse.info.found);
        assert_eq!(parse.notes, vec![LEGACY_NOTE.to_owned()]);
    }

    #[test]
    fn magic_must_be_16_byte_aligned() {
        let mut buf = vec![0u8; 8];
        buf.extend_from_slice(&BUILDINFO_MAGIC[..]);
        assert_eq!(find_magic(&buf, 0), None, "offset 8 is not aligned");
        let mut aligned = vec![0u8; 16];
        aligned.extend_from_slice(&BUILDINFO_MAGIC[..]);
        assert_eq!(find_magic(&aligned, 0), Some(16));
        // base 偏移参与对齐判定：块起点为 8 时，块内 i=8 才是文件偏移 16。
        assert_eq!(find_magic(&buf, 8), Some(8));
    }

    #[test]
    fn uvarint_rejects_unterminated_and_overlong() {
        assert_eq!(uvarint(&[0x05]), Some((5, 1)));
        assert_eq!(uvarint(&[0x88, 0x03]), Some((392, 2)));
        assert_eq!(uvarint(&[0x80, 0x80]), None);
        assert_eq!(uvarint(&[0xff; 12]), None);
        assert_eq!(uvarint(&[]), None);
    }

    #[test]
    fn invalid_or_extended_vcs_revision_is_ignored() {
        for bad in [
            format!("build\tvcs.revision={}\tinjected\n", "a".repeat(40)),
            format!("build\tvcs.revision={}\n", "z".repeat(40)),
            format!(
                "build\tvcs.revision={}\nbuild\tvcs.revision={}\n",
                "a".repeat(40),
                "a".repeat(40)
            ),
        ] {
            let parse = parse_at_magic(&synth("go1.26.10", &bad));
            assert!(parse.info.found);
            assert_eq!(parse.info.vcs_revision, "", "{bad}");
            assert!(parse
                .notes
                .iter()
                .any(|note| note.contains("revision ignored")));
        }
    }

    #[test]
    fn non_go_bytes_have_no_magic() {
        assert_eq!(find_magic(b"not a go binary\n", 0), None);
        assert_eq!(find_magic(&[0u8; 4096], 0), None);
    }
}
