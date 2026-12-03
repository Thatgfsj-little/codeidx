//! 产物溯源（inspect_artifact）：只读本地文件，比对二进制自报的提交与候选树 HEAD。
//!
//! 设计边界（必须如实呈现，不得夸大）：
//! - 全程只读打开产物，**绝不执行**它，也不调用 go 工具链、不联网、不碰 docker；
//! - 不依赖 mount：候选树直接调用 [`crate::provenance::git_provenance`] 读 HEAD；
//! - 匹配只有一个判据：`git.head == go_buildinfo.vcs_revision`。
//!   读不到 vcs_revision 时 `matched_tree` 恒为空串，绝不靠"只有一个候选"之类
//!   的启发式去猜；
//! - HEAD 相同不等于源码逐字节相同：`vcs.modified=true`、候选树自身脏、
//!   构建参数不同都会写进 notes。
//!
//! 内存策略：**流式**单遍扫描（1 MiB 块 + 13 字节重叠，兼容跨块魔数），
//! 同一遍里增量喂 sha256；只有定位到魔数后才按偏移 seek 读一个
//! 不超过 [`SEGMENT_WINDOW`] 的窗口来解析字符串区。
//! 因此峰值内存与文件大小无关（不 mmap、不整文件进内存），
//! 代价是 modinfo 超过窗口时只能如实报告截断。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use codeidx_protocol::tools::{
    ArtifactCandidate, ArtifactReport, GoBuildInfo, MAX_ARTIFACT_CANDIDATES,
};
use sha2::{Digest, Sha256};

use crate::artifact_buildinfo::{self, BUILDINFO_MAGIC};
use crate::provenance::git_provenance;

/// 流式扫描块大小。
const CHUNK: usize = 1024 * 1024;

/// 魔数跨块重叠保留字节数（魔数长度 - 1）。
const OVERLAP: usize = BUILDINFO_MAGIC.len() - 1;

/// 定位到魔数后读取的解析窗口上限（8 MiB，足够容纳超大 modinfo）。
pub const SEGMENT_WINDOW: usize = 8 * 1024 * 1024;

/// 候选超限提示。
fn too_many_candidates(count: usize) -> String {
    format!("too many candidates: {count} > {MAX_ARTIFACT_CANDIDATES}")
}

/// 按魔数判定容器格式；读不出来一律 "unknown"，不猜。
pub fn detect_format(head: &[u8]) -> &'static str {
    if head.starts_with(&[0x7f, b'E', b'L', b'F']) {
        return "elf";
    }
    if head.starts_with(b"MZ") {
        return "pe";
    }
    // Mach-O：32/64 位、大小端四种魔数，外加 universal binary 的 fat 魔数。
    const MACHO: [[u8; 4]; 6] = [
        [0xfe, 0xed, 0xfa, 0xce],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xcf, 0xfa, 0xed, 0xfe],
        [0xca, 0xfe, 0xba, 0xbe],
        [0xbe, 0xba, 0xfe, 0xca],
    ];
    if MACHO.iter().any(|magic| head.starts_with(magic)) {
        return "macho";
    }
    "unknown"
}

/// 单遍扫描的产物事实：大小、sha256、格式、buildinfo 偏移。
struct ScanResult {
    size: u64,
    sha256: String,
    format: &'static str,
    magic_at: Option<u64>,
}

/// 流式扫描：一次读文件，同时算 sha256 并定位第一个 16 字节对齐的魔数。
fn scan(path: &Path) -> std::io::Result<ScanResult> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK + OVERLAP];
    let mut carry = 0usize; // 上一块尾部保留的字节数
    let mut base = 0u64; // buf[0] 在文件中的绝对偏移
    let mut magic_at: Option<u64> = None;
    let mut format: &'static str = "unknown";
    let mut first_chunk = true;
    loop {
        let read = read_fully(&mut file, &mut buf[carry..])?;
        if read == 0 && carry == 0 {
            break;
        }
        let filled = carry + read;
        // sha256 只喂新读到的字节，重叠部分不能重复计入。
        hasher.update(&buf[carry..filled]);
        if first_chunk {
            format = detect_format(&buf[..filled]);
            first_chunk = false;
        }
        if magic_at.is_none() {
            if let Some(offset) = artifact_buildinfo::find_magic(&buf[..filled], base) {
                magic_at = Some(base + offset as u64);
            }
        }
        if read == 0 {
            break;
        }
        // 保留尾部 OVERLAP 字节，让跨块的魔数仍能被匹配到。
        carry = OVERLAP.min(filled);
        base += (filled - carry) as u64;
        buf.copy_within(filled - carry..filled, 0);
    }
    Ok(ScanResult {
        size,
        sha256: format!("{:x}", hasher.finalize()),
        format,
        magic_at,
    })
}

/// 反复 read 直到填满或 EOF（单次 read 可能短读）。
fn read_fully(file: &mut File, mut dst: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0usize;
    while !dst.is_empty() {
        match file.read(dst) {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                dst = &mut dst[n..];
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

/// 读取魔数处的解析窗口（不超过 [`SEGMENT_WINDOW`]）。
fn read_window(path: &Path, offset: u64, size: u64) -> std::io::Result<Vec<u8>> {
    let want = (size.saturating_sub(offset)).min(SEGMENT_WINDOW as u64) as usize;
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; want];
    let read = read_fully(&mut file, &mut buf)?;
    buf.truncate(read);
    Ok(buf)
}

/// 核心实现：检查产物并与候选树比对。
///
/// 失败只在"产物打不开"时返回 Err；候选树读不到 git 一律降级为
/// `match="no_git"`，不影响整体回执。
pub fn inspect_artifact(
    artifact_path: &Path,
    candidates: &[String],
) -> Result<ArtifactReport, String> {
    if candidates.len() > MAX_ARTIFACT_CANDIDATES {
        return Err(too_many_candidates(candidates.len()));
    }
    let scanned = scan(artifact_path)
        .map_err(|e| format!("cannot read artifact {}: {e}", artifact_path.display()))?;
    let mut notes: Vec<String> = Vec::new();
    let mut info = GoBuildInfo::default();
    match scanned.magic_at {
        Some(offset) => match read_window(artifact_path, offset, scanned.size) {
            Ok(window) => {
                let parsed = artifact_buildinfo::parse_at_magic(&window);
                info = parsed.info;
                notes.extend(parsed.notes);
            }
            Err(e) => notes.push(format!("buildinfo segment unreadable: {e}")),
        },
        None => notes.push(
            "未找到 Go buildinfo 段（可能不是 Go 二进制、已被 strip 或经过壳处理）".to_owned(),
        ),
    }
    if info.found && info.vcs_revision.is_empty() {
        notes.push(
            "未嵌入 vcs 信息（可能 -buildvcs=false 或无 .git 构建），只能比对依赖或做可复现构建"
                .to_owned(),
        );
    }
    if info.vcs_modified == "true" {
        notes.push(
            "二进制 vcs.modified=true：构建时工作区有改动，HEAD 匹配不代表源码逐字节一致"
                .to_owned(),
        );
    }
    let (entries, matches) = compare_candidates(candidates, &info.vcs_revision);
    let matched_tree = matches.first().cloned().unwrap_or_default();
    if matches.len() > 1 {
        notes.push(format!(
            "多个候选 HEAD 命中（取第一个）：{}",
            matches.join(", ")
        ));
    }
    for entry in &entries {
        if entry.r#match == "head" && entry.dirty {
            notes.push(format!("候选 HEAD 匹配但候选工作区 dirty：{}", entry.path));
        } else if entry.r#match == "head" && !entry.dirty_counts_known {
            notes.push(format!(
                "候选 HEAD 匹配，但候选工作区状态未知（git status 失败），不能确认其干净：{}",
                entry.path
            ));
        }
    }
    if !info.vcs_revision.is_empty() && matched_tree.is_empty() && !candidates.is_empty() {
        notes.push(
            "没有候选树的 HEAD 等于二进制记录的提交；请补充候选或确认该提交是否已拉取".to_owned(),
        );
    }
    Ok(ArtifactReport {
        artifact_path: artifact_path.display().to_string(),
        size: scanned.size,
        sha256: scanned.sha256,
        format: scanned.format.to_owned(),
        go_buildinfo: info,
        matched_tree,
        candidates: entries,
        notes,
    })
}

/// 逐候选读 git 身份并与 revision 比对；返回 (明细, 命中路径列表)。
fn compare_candidates(
    candidates: &[String],
    revision: &str,
) -> (Vec<ArtifactCandidate>, Vec<String>) {
    let mut entries = Vec::with_capacity(candidates.len());
    let mut matches = Vec::new();
    for path in candidates {
        let git = git_provenance(Path::new(path));
        // 无 vcs_revision 时一律 "none"：没有判据就不许声称匹配。
        let verdict = if !git.detected {
            "no_git"
        } else if !revision.is_empty() && git.head == revision {
            "head"
        } else {
            "none"
        };
        if verdict == "head" {
            matches.push(path.clone());
        }
        entries.push(ArtifactCandidate {
            path: path.clone(),
            git_detected: git.detected,
            head: git.head,
            // status 读不到时保持 false，但由 dirty_counts_known 标注为未知。
            dirty: git.dirty_counts_known && (git.dirty_tracked > 0 || git.untracked > 0),
            dirty_counts_known: git.dirty_counts_known,
            git_reason: git.reason.clone(),
            r#match: verdict.to_owned(),
        });
    }
    (entries, matches)
}
