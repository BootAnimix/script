use crate::descriptor::{lint_descriptor_text, parse_descriptor_lenient, DescriptorLint};
use crate::error::CoreError;
use crate::frames::is_frame_file_name;
use crate::model::AnimationDescriptor;
use crate::qmg::is_qmg_file_name;
use crate::util::{persist_over, temp_file_beside};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

pub const MAX_EXTRACTION_ENTRIES: usize = 20_000;
pub const MAX_SINGLE_ENTRY_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB per frame/asset
pub const MAX_TOTAL_UNCOMPRESSED_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB total
const MAX_DESCRIPTOR_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveEntryInfo {
    pub name: String,
    pub uncompressed_size: u64,
    pub compressed_size: u64,
    pub compression_method: String,
    pub compression_code: u16,
    pub crc32: u32,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveInspection {
    pub archive_size_bytes: u64,
    pub entries: Vec<ArchiveEntryInfo>,
    pub duplicate_entries: Vec<String>,
    pub unsafe_paths: Vec<String>,
    pub compressed_entries: Vec<String>,
    pub has_desc_txt: bool,
    pub parsed_descriptor: Option<AnimationDescriptor>,
    pub descriptor_error: Option<String>,
    /// Byte-level `desc.txt` problems that only show up on a device.
    #[serde(default)]
    pub descriptor_lints: Vec<DescriptorLint>,
    pub part_frame_counts: BTreeMap<String, usize>,
}

/// What an archive would show on a phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveContent<'a> {
    /// A `bootanimation.zip`.
    BootAnimation,
    /// A module that contains a `bootanimation.zip` with this path.
    Module(&'a str),
    /// The `.qmg` files of Samsung phones, usually in a module.
    Samsung,
    Unknown,
}

impl ArchiveInspection {
    pub fn content(&self) -> ArchiveContent<'_> {
        if self.has_desc_txt {
            return ArchiveContent::BootAnimation;
        }
        let inner = self
            .entries
            .iter()
            .find(|e| !e.is_dir && e.name.ends_with("/bootanimation.zip"));
        match inner {
            Some(inner) => ArchiveContent::Module(&inner.name),
            None if self.samsung_animations().next().is_some() => ArchiveContent::Samsung,
            None => ArchiveContent::Unknown,
        }
    }

    pub fn samsung_animations(&self) -> impl Iterator<Item = &ArchiveEntryInfo> {
        self.entries
            .iter()
            .filter(|e| !e.is_dir && is_qmg_file_name(&e.name))
    }
}

/// Copy the `bootanimation.zip` of a module into a file of its own.
pub(crate) fn extract_inner_animation(
    module: &Path,
    name: &str,
    dest: &Path,
) -> Result<(), CoreError> {
    let archive_error = |e: zip::result::ZipError| CoreError::Archive(e.to_string());
    let mut module = ZipArchive::new(BufReader::new(File::open(module)?)).map_err(archive_error)?;
    let mut entry = module
        .by_name(name)
        .map_err(archive_error)?
        .take(MAX_TOTAL_UNCOMPRESSED_BYTES);
    std::io::copy(&mut entry, &mut File::create(dest)?)?;
    if entry.limit() == 0 {
        return Err(CoreError::Archive(format!("'{name}' is too large")));
    }
    Ok(())
}

/// Read-only inspection of the `bootanimation.zip` in a module.
pub fn inspect_inner_animation(module: &Path, name: &str) -> Result<ArchiveInspection, CoreError> {
    let dir = tempfile::tempdir()?;
    let unpacked = dir.path().join("bootanimation.zip");
    extract_inner_animation(module, name, &unpacked)?;
    inspect_zip_file(&unpacked)
}

/// Split an entry path into its part directory and file name, the same way
/// `BootAnimation.cpp` does: everything before the last `/` is the part path.
pub(crate) fn split_entry_path(name: &str) -> Option<(&str, &str)> {
    name.rsplit_once('/').filter(|(_, leaf)| !leaf.is_empty())
}

/// Read-only inspection of a ZIP archive on disk. Never modifies the source file.
pub fn inspect_zip_file(path: &Path) -> Result<ArchiveInspection, CoreError> {
    let file = File::open(path)
        .map_err(|e| CoreError::Archive(format!("cannot open '{}': {e}", path.display())))?;
    let archive_size_bytes = file.metadata()?.len();
    inspect_zip_reader(BufReader::new(file), archive_size_bytes)
}

pub fn inspect_zip_reader<R: Read + Seek>(
    mut reader: R,
    archive_size_bytes: u64,
) -> Result<ArchiveInspection, CoreError> {
    // `ZipArchive` silently keeps only the last of several same-named entries,
    // so duplicates have to be read from the central directory itself.
    let raw_names = scan_central_directory_names(&mut reader).unwrap_or_default();
    reader.seek(SeekFrom::Start(0))?;

    let mut archive = ZipArchive::new(reader)
        .map_err(|e| CoreError::Archive(format!("not a readable ZIP file: {e}")))?;

    let mut raw_seen = HashSet::new();
    let mut duplicate_entries: Vec<String> = Vec::new();
    for raw_name in &raw_names {
        if !raw_seen.insert(raw_name.as_str()) && !duplicate_entries.contains(raw_name) {
            duplicate_entries.push(raw_name.clone());
        }
    }

    let mut entries = Vec::with_capacity(archive.len());
    let mut unsafe_paths = Vec::new();
    let mut compressed_entries = Vec::new();
    let mut has_desc_txt = false;
    let mut part_frame_counts: BTreeMap<String, usize> = BTreeMap::new();

    for i in 0..archive.len() {
        // Raw access: metadata must be readable even when an entry uses a
        // compression method this build cannot decode.
        let entry = archive
            .by_index_raw(i)
            .map_err(|e| CoreError::Archive(format!("corrupt zip entry #{i}: {e}")))?;

        let name = entry.name().to_string();
        if !is_safe_archive_entry_path(&name) {
            unsafe_paths.push(name.clone());
        }

        let is_dir = entry.is_dir();
        let (method_name, method_code) = compression_method_label(entry.compression());
        if is_dir {
            let trimmed = name.trim_end_matches('/');
            if !trimmed.is_empty() {
                part_frame_counts.entry(trimmed.to_string()).or_insert(0);
            }
        } else {
            if method_code != 0 {
                compressed_entries.push(name.clone());
            }
            if name == "desc.txt" {
                has_desc_txt = true;
            } else if let Some((dir_name, leaf)) = split_entry_path(&name) {
                let count = part_frame_counts.entry(dir_name.to_string()).or_insert(0);
                if is_frame_file_name(leaf) {
                    *count += 1;
                }
            }
        }

        entries.push(ArchiveEntryInfo {
            name,
            uncompressed_size: entry.size(),
            compressed_size: entry.compressed_size(),
            compression_method: method_name,
            compression_code: method_code,
            crc32: entry.crc32(),
            is_dir,
        });
    }
    // Intermediate directories (`a/` above `a/part0/`) hold no frames and are not parts.
    let nested: Vec<String> = part_frame_counts
        .iter()
        .filter(|(dir, count)| {
            **count == 0
                && part_frame_counts
                    .keys()
                    .any(|other| other.starts_with(&format!("{dir}/")))
        })
        .map(|(dir, _)| dir.clone())
        .collect();
    for dir in nested {
        part_frame_counts.remove(&dir);
    }

    let mut parsed_descriptor = None;
    let mut descriptor_error = None;
    let mut descriptor_lints = Vec::new();
    if has_desc_txt {
        match read_descriptor_text(&mut archive) {
            Ok(text) => {
                descriptor_lints = lint_descriptor_text(&text);
                match parse_descriptor_lenient(&text) {
                    Ok(desc) => parsed_descriptor = Some(desc),
                    Err(err) => descriptor_error = Some(err.to_string()),
                }
            }
            Err(message) => descriptor_error = Some(message),
        }
    }

    Ok(ArchiveInspection {
        archive_size_bytes,
        entries,
        duplicate_entries,
        unsafe_paths,
        compressed_entries,
        has_desc_txt,
        parsed_descriptor,
        descriptor_error,
        descriptor_lints,
        part_frame_counts,
    })
}

fn read_descriptor_text<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<String, String> {
    let entry = archive
        .by_name("desc.txt")
        .map_err(|e| format!("desc.txt cannot be read: {e}"))?;
    let mut bytes = Vec::new();
    entry
        .take(MAX_DESCRIPTOR_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("desc.txt cannot be read: {e}"))?;
    if bytes.len() as u64 > MAX_DESCRIPTOR_BYTES {
        return Err(format!(
            "desc.txt is larger than {} KiB and is not a boot animation descriptor",
            MAX_DESCRIPTOR_BYTES / 1024
        ));
    }
    String::from_utf8(bytes).map_err(|_| "desc.txt is not valid UTF-8 text".to_string())
}

/// Input entry for deterministic `bootanimation.zip` creation.
#[derive(Debug, Clone)]
pub struct ArchiveBuildEntry {
    pub archive_path: String,
    pub bytes: Vec<u8>,
}

/// Build an uncompressed (`ZIP_STORED`) `bootanimation.zip` transactionally.
/// Reopens and verifies the generated archive before committing it to `dest_path`.
pub fn write_stored_bootanimation_zip(
    entries: &[ArchiveBuildEntry],
    dest_path: &Path,
) -> Result<ArchiveInspection, CoreError> {
    let (temp_file, inspection) =
        stage_bootanimation_zip(entries, dest_path, CompressionMethod::Stored)?;
    persist_over(temp_file, dest_path)?;
    Ok(inspection)
}

/// Write and verify the archive in a temporary file beside `dest_path`, leaving
/// the final rename to the caller so further checks can run first.
pub(crate) fn stage_bootanimation_zip(
    entries: &[ArchiveBuildEntry],
    dest_path: &Path,
    method: CompressionMethod,
) -> Result<(tempfile::NamedTempFile, ArchiveInspection), CoreError> {
    if entries.is_empty() {
        return Err(CoreError::Archive(
            "cannot build empty bootanimation archive".to_string(),
        ));
    }

    let mut seen = HashSet::new();
    let mut ordered_entries: Vec<&ArchiveBuildEntry> = entries.iter().collect();

    // Deterministic entry order: `desc.txt` first, top-level metadata next, then parts in order.
    ordered_entries.sort_by(|a, b| {
        entry_sort_rank(&a.archive_path)
            .cmp(&entry_sort_rank(&b.archive_path))
            .then_with(|| a.archive_path.cmp(&b.archive_path))
    });

    for item in &ordered_entries {
        if !is_safe_archive_entry_path(&item.archive_path) {
            return Err(CoreError::Archive(format!(
                "refusing to write unsafe archive path '{}'",
                item.archive_path
            )));
        }
        if !seen.insert(item.archive_path.as_str()) {
            return Err(CoreError::Archive(format!(
                "duplicate archive entry path '{}'",
                item.archive_path
            )));
        }
    }

    let temp_file = temp_file_beside(dest_path, ".zip")?;
    {
        let mut zip_writer = ZipWriter::new(BufWriter::new(temp_file.as_file()));
        let options = deterministic_file_options(method);
        for item in &ordered_entries {
            zip_writer
                .start_file(&item.archive_path, options)
                .map_err(|e| CoreError::Archive(format!("zip start_file failed: {e}")))?;
            zip_writer.write_all(&item.bytes)?;
        }
        zip_writer
            .finish()
            .map_err(|e| CoreError::Archive(format!("zip finish failed: {e}")))?
            .flush()?;
    }

    // Reopen and verify all mandatory invariants BEFORE touching dest_path.
    let inspection = inspect_zip_file(temp_file.path())?;
    if !inspection.has_desc_txt {
        return Err(CoreError::Archive(
            "post-build verification failed: desc.txt missing from archive".to_string(),
        ));
    }
    if !inspection.compressed_entries.is_empty() {
        return Err(CoreError::Archive(format!(
            "post-build verification failed: inner bootanimation entries must use ZIP_STORED (0), found compressed entries: {:?}",
            inspection.compressed_entries
        )));
    }
    if !inspection.unsafe_paths.is_empty() || !inspection.duplicate_entries.is_empty() {
        return Err(CoreError::Archive(
            "post-build verification failed: unsafe or duplicate paths detected".to_string(),
        ));
    }
    Ok((temp_file, inspection))
}

/// Fixed timestamp and permissions, so identical input gives identical bytes.
pub(crate) fn deterministic_file_options(method: CompressionMethod) -> SimpleFileOptions {
    let fixed_time =
        DateTime::from_date_and_time(2025, 1, 1, 0, 0, 0).unwrap_or_else(|_| DateTime::default());
    SimpleFileOptions::default()
        .compression_method(method)
        .last_modified_time(fixed_time)
        .unix_permissions(0o644)
}

/// Safely extract a ZIP archive into `dest_dir`.
///
/// Enforces path traversal protection, symlink rejection, and decompression
/// size bounds. All whole-archive checks run before the first byte is written;
/// callers that must not leave partial output extract into a staging directory.
pub fn safe_extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<Vec<PathBuf>, CoreError> {
    let inspection = inspect_zip_file(zip_path)?;
    if !inspection.unsafe_paths.is_empty() {
        return Err(CoreError::Archive(format!(
            "refusing to extract archive with unsafe paths: {:?}",
            inspection.unsafe_paths
        )));
    }
    if !inspection.duplicate_entries.is_empty() {
        return Err(CoreError::Archive(format!(
            "refusing to extract archive with duplicate entries: {:?}",
            inspection.duplicate_entries
        )));
    }
    // `A.png` and `a.png` are one file on Windows and macOS; extracting both
    // would silently lose a frame.
    let mut folded = HashSet::new();
    for entry in inspection.entries.iter().filter(|e| !e.is_dir) {
        if !folded.insert(entry.name.to_lowercase()) {
            return Err(CoreError::Archive(format!(
                "refusing to extract entries that differ only by letter case: '{}'",
                entry.name
            )));
        }
    }
    if inspection.entries.len() > MAX_EXTRACTION_ENTRIES {
        return Err(CoreError::Archive(format!(
            "archive entry count {} exceeds limit {}",
            inspection.entries.len(),
            MAX_EXTRACTION_ENTRIES
        )));
    }

    let file = BufReader::new(File::open(zip_path)?);
    let mut archive = ZipArchive::new(file)
        .map_err(|e| CoreError::Archive(format!("not a readable ZIP file: {e}")))?;
    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .map_err(|e| CoreError::Archive(format!("zip entry error: {e}")))?;
        if entry.is_symlink() {
            return Err(CoreError::Archive(format!(
                "refusing to extract symlink entry '{}'",
                entry.name()
            )));
        }
    }

    std::fs::create_dir_all(dest_dir)?;
    let dest_canonical = dest_dir.canonicalize()?;
    let mut total_written: u64 = 0;
    let mut extracted_files = Vec::new();

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| CoreError::Archive(format!("zip entry error: {e}")))?;
        let name = entry.name().to_string();
        // Join segment by segment: on Windows the canonical root is a verbatim
        // `\\?\` path, where a literal `/` is not treated as a separator.
        let out_path = name
            .trim_end_matches('/')
            .split('/')
            .fold(dest_canonical.clone(), |path, segment| path.join(segment));

        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Never trust the declared size: cap what is actually decompressed.
        let mut out_file = File::create(&out_path)?;
        let copied = std::io::copy(&mut entry.take(MAX_SINGLE_ENTRY_BYTES + 1), &mut out_file)?;
        total_written = total_written.saturating_add(copied);
        if copied > MAX_SINGLE_ENTRY_BYTES || total_written > MAX_TOTAL_UNCOMPRESSED_BYTES {
            drop(out_file);
            let _ = std::fs::remove_file(&out_path);
            return Err(CoreError::Archive(format!(
                "entry '{name}' exceeds the extraction limits ({} MiB per file, {} MiB in total)",
                MAX_SINGLE_ENTRY_BYTES / (1024 * 1024),
                MAX_TOTAL_UNCOMPRESSED_BYTES / (1024 * 1024)
            )));
        }
        extracted_files.push(out_path);
    }

    Ok(extracted_files)
}

pub fn is_safe_archive_entry_path(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\\')
        || name.contains(':')
        || name.contains('\0')
    {
        return false;
    }
    let trimmed = name.trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return false;
        }
    }
    let path = Path::new(trimmed);
    for comp in path.components() {
        if !matches!(comp, Component::Normal(_)) {
            return false;
        }
    }
    true
}

fn entry_sort_rank(path: &str) -> u8 {
    if path == "desc.txt" {
        0
    } else if !path.contains('/') {
        1
    } else {
        2
    }
}

fn compression_method_label(method: CompressionMethod) -> (String, u16) {
    match method {
        CompressionMethod::Stored => ("Stored".to_string(), 0),
        CompressionMethod::Deflated => ("Deflated".to_string(), 8),
        // Any other method is reported with a sentinel: it is always invalid here.
        other => (format!("{other:?}"), 999),
    }
}

/// Entry names exactly as listed in the central directory, duplicates included.
///
/// The directory is located through the end-of-central-directory record rather
/// than by searching for header signatures: boot animations are stored
/// uncompressed, so a nested ZIP (a Magisk module wraps one) carries its own
/// headers verbatim and a signature scan would count those too.
fn scan_central_directory_names<R: Read + Seek>(reader: &mut R) -> std::io::Result<Vec<String>> {
    const EOCD_LEN: usize = 22;
    let file_len = reader.seek(SeekFrom::End(0))?;
    let tail_len = file_len.min((EOCD_LEN + u16::MAX as usize) as u64);
    reader.seek(SeekFrom::Start(file_len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    reader.read_exact(&mut tail)?;

    let u16_at = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]) as usize;
    let u32_at =
        |b: &[u8], at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as u64;

    let Some(eocd) = (0..=tail.len().saturating_sub(EOCD_LEN)).rev().find(|&at| {
        tail.len() >= at + EOCD_LEN
            && tail[at..at + 4] == [0x50, 0x4b, 0x05, 0x06]
            && at + EOCD_LEN + u16_at(&tail, at + 20) <= tail.len()
    }) else {
        return Ok(Vec::new());
    };
    let directory_size = u32_at(&tail, eocd + 12);
    let directory_end = file_len - tail_len + eocd as u64;
    if directory_size > directory_end {
        // ZIP64 sentinel or a damaged record; `ZipArchive` reports the latter.
        return Ok(Vec::new());
    }
    reader.seek(SeekFrom::Start(directory_end - directory_size))?;
    let mut directory = vec![0u8; directory_size as usize];
    reader.read_exact(&mut directory)?;

    let mut names = Vec::new();
    let mut at = 0;
    while at + 46 <= directory.len() && directory[at..at + 4] == [0x50, 0x4b, 0x01, 0x02] {
        let name_start = at + 46;
        let name_end = name_start + u16_at(&directory, at + 28);
        if name_end > directory.len() {
            break;
        }
        names.push(String::from_utf8_lossy(&directory[name_start..name_end]).into_owned());
        at = name_end + u16_at(&directory, at + 30) + u16_at(&directory, at + 32);
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_archive_is_recognised_by_what_it_contains() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("some.zip");
        let inspect = |names: &[&str]| {
            let mut zip = ZipWriter::new(File::create(&path).unwrap());
            for name in names {
                zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            }
            zip.finish().unwrap();
            inspect_zip_file(&path).unwrap()
        };

        let plain = inspect(&["desc.txt", "part0/0.png"]);
        assert_eq!(plain.content(), ArchiveContent::BootAnimation);
        let inner = "system/product/media/bootanimation.zip";
        let module = inspect(&["module.prop", inner]);
        assert_eq!(module.content(), ArchiveContent::Module(inner));
        let samsung = inspect(&["module.prop", "__MACOSX/._a.qmg", "system/media/a.QMG"]);
        assert_eq!(samsung.content(), ArchiveContent::Samsung);
        let names = samsung.samsung_animations().map(|e| e.name.as_str());
        assert_eq!(names.collect::<Vec<_>>(), ["system/media/a.QMG"]);
        let other = inspect(&["photos/1.png", "__MACOSX/._a.qmg"]);
        assert_eq!(other.content(), ArchiveContent::Unknown);
    }

    #[test]
    fn stored_zip_builder_verifies_compression_zero_and_is_deterministic() {
        let dir = tempfile::tempdir().unwrap();
        let out_a = dir.path().join("boot_a.zip");
        let out_b = dir.path().join("boot_b.zip");

        let entries = vec![
            ArchiveBuildEntry {
                archive_path: "part0/00001.png".to_string(),
                bytes: vec![1, 2, 3, 4],
            },
            ArchiveBuildEntry {
                archive_path: "desc.txt".to_string(),
                bytes: b"1080 1920 60\np 1 0 part0\n".to_vec(),
            },
            ArchiveBuildEntry {
                archive_path: "part0/00000.png".to_string(),
                bytes: vec![5, 6, 7, 8],
            },
        ];

        let inspect_a = write_stored_bootanimation_zip(&entries, &out_a).unwrap();
        let inspect_b = write_stored_bootanimation_zip(&entries, &out_b).unwrap();

        assert!(inspect_a.compressed_entries.is_empty());
        assert_eq!(inspect_a.entries[0].name, "desc.txt");
        assert_eq!(inspect_a.entries[1].name, "part0/00000.png");
        assert_eq!(inspect_a.entries[2].name, "part0/00001.png");
        for entry in &inspect_a.entries {
            assert_eq!(entry.compression_code, 0, "every entry must be Stored (0)");
        }

        // Byte-for-byte deterministic output check:
        assert_eq!(
            std::fs::read(&out_a).unwrap(),
            std::fs::read(&out_b).unwrap()
        );
        assert_eq!(inspect_a, inspect_b);
    }

    #[test]
    fn deflated_inner_zip_fails_verification_and_preserves_previous_valid_output() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("bootanimation.zip");

        let valid_entries = vec![ArchiveBuildEntry {
            archive_path: "desc.txt".to_string(),
            bytes: b"1080 1920 60\np 1 0 part0\n".to_vec(),
        }];
        write_stored_bootanimation_zip(&valid_entries, &dest).unwrap();
        let original_bytes = std::fs::read(&dest).unwrap();

        // Attempt to build with Deflated compression; must fail verification and leave original_bytes intact!
        let res = stage_bootanimation_zip(&valid_entries, &dest, CompressionMethod::Deflated);
        assert!(res.is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), original_bytes);
    }

    #[test]
    fn rejects_unsafe_traversal_paths() {
        assert!(!is_safe_archive_entry_path("../evil.sh"));
        assert!(!is_safe_archive_entry_path("part0/../../etc/passwd"));
        assert!(!is_safe_archive_entry_path("/absolute/path.png"));
        assert!(!is_safe_archive_entry_path("C:\\windows\\win.ini"));
        assert!(is_safe_archive_entry_path("desc.txt"));
        assert!(is_safe_archive_entry_path("part0/00000.png"));
    }

    #[test]
    fn safe_extract_rejects_traversal_and_duplicate_entries() {
        let dir = tempfile::tempdir().unwrap();
        let bad_zip = dir.path().join("bad.zip");
        {
            let f = File::create(&bad_zip).unwrap();
            let mut zw = ZipWriter::new(f);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zw.start_file("../escape.txt", opts).unwrap();
            zw.write_all(b"nope").unwrap();
            zw.finish().unwrap();
        }
        let target = dir.path().join("extracted");
        let err = safe_extract_zip(&bad_zip, &target).unwrap_err();
        assert!(err.to_string().contains("unsafe paths"));
        assert!(!dir.path().join("escape.txt").exists());
    }

    fn raw_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zw = ZipWriter::new(File::create(path).unwrap());
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(bytes).unwrap();
        }
        zw.finish().unwrap();
    }

    #[test]
    fn nested_stored_zip_headers_are_not_counted_as_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("inner.zip");
        raw_zip(&inner, &[("desc.txt", b"1 1 1\n"), ("part0/0.png", b"x")]);
        let inner_bytes = std::fs::read(&inner).unwrap();
        let outer = dir.path().join("outer.zip");
        raw_zip(
            &outer,
            &[
                ("a/bootanimation.zip", &inner_bytes),
                ("b/bootanimation.zip", &inner_bytes),
            ],
        );
        let report = inspect_zip_file(&outer).unwrap();
        assert!(report.duplicate_entries.is_empty(), "{report:?}");
        assert_eq!(report.entries.len(), 2);
    }

    #[test]
    fn real_duplicates_are_found_in_the_central_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dup.zip");
        raw_zip(
            &path,
            &[
                ("desc.txt", b"1 1 1\n"),
                ("p/0.png", b"a"),
                ("p/1.png", b"b"),
            ],
        );
        // The writer refuses duplicates, so rename `1.png` to `0.png` in place.
        let mut bytes = std::fs::read(&path).unwrap();
        for at in 0..bytes.len() - 7 {
            if &bytes[at..at + 7] == b"p/1.png" {
                bytes[at + 2] = b'0';
            }
        }
        std::fs::write(&path, bytes).unwrap();
        let report = inspect_zip_file(&path).unwrap();
        assert_eq!(report.duplicate_entries, vec!["p/0.png".to_string()]);
        assert!(safe_extract_zip(&path, &dir.path().join("out")).is_err());
    }

    #[test]
    fn unreadable_descriptor_is_an_error_not_silence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.zip");
        raw_zip(&path, &[("desc.txt", &[0xff, 0xfe, 0x00, 0x31])]);
        let report = inspect_zip_file(&path).unwrap();
        assert!(report.descriptor_error.unwrap().contains("UTF-8"));

        let huge = vec![b'#'; 300 * 1024];
        raw_zip(&path, &[("desc.txt", &huge)]);
        assert!(inspect_zip_file(&path).unwrap().descriptor_error.is_some());
    }

    #[test]
    fn nested_part_directories_are_counted_by_full_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested.zip");
        raw_zip(
            &path,
            &[
                ("desc.txt", b"1 1 1\np 1 0 a/b\n"),
                ("a/b/0.png", b"x"),
                ("a/b/audio.wav", b"x"),
            ],
        );
        let report = inspect_zip_file(&path).unwrap();
        assert_eq!(report.part_frame_counts.get("a/b"), Some(&1));
        assert_eq!(report.part_frame_counts.len(), 1);
    }

    #[test]
    fn case_only_collisions_are_refused_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("case.zip");
        raw_zip(&path, &[("p/A.png", b"1"), ("p/a.png", b"2")]);
        let out = dir.path().join("out");
        assert!(safe_extract_zip(&path, &out).is_err());
        assert!(!out.exists());
    }
}
