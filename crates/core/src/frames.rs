use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FrameFormat {
    Png,
    Jpeg,
}

impl FrameFormat {
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }

    pub fn canonical_extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }
}

/// Irrelevant once frames have been imported, because they are renumbered.
pub(crate) const PADDING_WARNING: &str =
    "frame numbers have different lengths, so some ZIP readers sort them wrongly";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderedFrame {
    /// Original file path or archive entry name.
    pub source_name: String,
    /// Prefix before trailing digits (e.g. `frame_` in `frame_0001.png`).
    pub prefix: String,
    /// Parsed numeric index if the stem ends with digits.
    pub numeric_index: Option<u64>,
    /// Digit padding width in the original filename.
    pub digit_width: usize,
    /// Detected image format.
    pub format: FrameFormat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameSequenceReport {
    pub frames: Vec<OrderedFrame>,
    pub has_numbering_gaps: bool,
    pub inconsistent_padding: bool,
    pub mixed_prefixes: bool,
    pub warnings: Vec<String>,
}

/// Deterministic natural/numeric frame ordering.
/// Never relies on filesystem iteration order.
pub fn order_frame_names<I, S>(names: I) -> Result<FrameSequenceReport, CoreError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut parsed_items: Vec<OrderedFrame> = Vec::new();
    let mut exact_seen: HashSet<String> = HashSet::new();

    for raw in names {
        let name = raw.as_ref();
        if name.trim().is_empty() {
            continue;
        }
        let path = Path::new(name);
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| CoreError::FrameOrder(format!("invalid frame filename '{name}'")))?;

        if file_name.eq_ignore_ascii_case("trim.txt")
            || file_name.eq_ignore_ascii_case("audio.wav")
            || file_name.eq_ignore_ascii_case("desc.txt")
        {
            continue;
        }

        let lower_key = file_name.to_ascii_lowercase();
        if !exact_seen.insert(lower_key) {
            return Err(CoreError::FrameOrder(format!(
                "duplicate frame filename detected: '{file_name}'"
            )));
        }

        let ext = path.extension().and_then(|s| s.to_str()).ok_or_else(|| {
            CoreError::FrameOrder(format!("frame '{file_name}' has no extension"))
        })?;

        let format = FrameFormat::from_extension(ext).ok_or_else(|| {
            CoreError::FrameOrder(format!(
                "unsupported frame extension '.{ext}' in '{file_name}' (expected .png or .jpg)"
            ))
        })?;

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| CoreError::FrameOrder(format!("invalid stem in '{file_name}'")))?;

        let (prefix, numeric_index, digit_width) = split_stem_number(stem);

        parsed_items.push(OrderedFrame {
            source_name: name.to_string(),
            prefix,
            numeric_index,
            digit_width,
            format,
        });
    }

    if parsed_items.is_empty() {
        return Err(CoreError::FrameOrder(
            "no valid frame images (.png/.jpg) found in sequence".to_string(),
        ));
    }

    // Check for duplicate logical frame numbers within the same prefix (e.g. `01.png` and `001.png` or `001.png` and `001.jpg`).
    let mut logical_seen: BTreeMap<(String, u64), String> = BTreeMap::new();
    for item in &parsed_items {
        if let Some(num) = item.numeric_index {
            let key = (item.prefix.clone(), num);
            if let Some(prev) = logical_seen.insert(key, item.source_name.clone()) {
                return Err(CoreError::FrameOrder(format!(
                    "duplicate logical frame index {num} between '{}' and '{}'",
                    prev, item.source_name
                )));
            }
        }
    }

    parsed_items.sort_by(|a, b| match (&a.numeric_index, &b.numeric_index) {
        (Some(na), Some(nb)) => a
            .prefix
            .cmp(&b.prefix)
            .then_with(|| na.cmp(nb))
            .then_with(|| a.source_name.cmp(&b.source_name)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.source_name.cmp(&b.source_name),
    });

    let mut warnings = Vec::new();
    let prefixes: BTreeSet<&str> = parsed_items.iter().map(|f| f.prefix.as_str()).collect();
    let mixed_prefixes = prefixes.len() > 1;
    if mixed_prefixes {
        warnings.push(format!(
            "frames use {} different names ({}); check that they are in the right order",
            prefixes.len(),
            prefixes
                .iter()
                .take(3)
                .map(|p| format!("'{p}…'"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let widths: HashSet<usize> = parsed_items
        .iter()
        .filter(|f| f.digit_width > 0)
        .map(|f| f.digit_width)
        .collect();
    let inconsistent_padding = widths.len() > 1;
    if inconsistent_padding {
        warnings.push(PADDING_WARNING.to_string());
    }

    let mut has_numbering_gaps = false;
    for pair in parsed_items.windows(2) {
        if pair[0].prefix == pair[1].prefix {
            if let (Some(a), Some(b)) = (pair[0].numeric_index, pair[1].numeric_index) {
                if b.saturating_sub(a) > 1 {
                    has_numbering_gaps = true;
                }
            }
        }
    }
    if has_numbering_gaps {
        warnings.push("numbering gaps detected in frame sequence".to_string());
    }

    Ok(FrameSequenceReport {
        frames: parsed_items,
        has_numbering_gaps,
        inconsistent_padding,
        mixed_prefixes,
        warnings,
    })
}

/// Whether a file name looks like an animation frame.
///
/// Hidden files are skipped: macOS leaves `._frame.png` resource forks next to
/// every real frame on non-HFS volumes, and those are not images.
pub fn is_frame_file_name(name: &str) -> bool {
    !name.starts_with('.')
        && Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| FrameFormat::from_extension(e).is_some())
}

/// Order strings the way people read them: `part2` before `part10`.
pub(crate) fn natural_key(name: &str) -> (String, u64, String) {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let (prefix, number, _) = split_stem_number(stem);
    (
        prefix.to_lowercase(),
        number.unwrap_or(u64::MAX),
        name.to_string(),
    )
}

/// Scan a directory on disk and return deterministically ordered frame paths.
pub fn scan_directory_frames(dir: &Path) -> Result<(Vec<PathBuf>, FrameSequenceReport), CoreError> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            if let Some(name) = entry.file_name().to_str().filter(|n| is_frame_file_name(n)) {
                names.push(name.to_string());
            }
        }
    }
    let report = order_frame_names(&names)?;
    let ordered_paths = report
        .frames
        .iter()
        .map(|f| dir.join(&f.source_name))
        .collect();
    Ok((ordered_paths, report))
}

/// Generate normalized sequential archive filenames (`00000.png`, `00001.png`, ...).
pub fn normalized_frame_name(index: usize, total_frames: usize, format: FrameFormat) -> String {
    let width = std::cmp::max(5, total_frames.saturating_sub(1).to_string().len());
    format!(
        "{index:0width$}.{}",
        format.canonical_extension(),
        width = width
    )
}

fn split_stem_number(stem: &str) -> (String, Option<u64>, usize) {
    // Windows numbers renamed files as `shot (1).png`.
    let stem = stem
        .strip_suffix(')')
        .filter(|inner| inner.ends_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(stem);
    let digit_start = stem
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(idx, _)| idx);

    match digit_start {
        Some(idx) => {
            let prefix = stem[..idx].to_string();
            let digits_str = &stem[idx..];
            match digits_str.parse::<u64>() {
                Ok(num) => (prefix, Some(num), digits_str.len()),
                // Longer than any frame counter (hashes, long timestamps):
                // treat the whole stem as an opaque name.
                Err(_) => (stem.to_string(), None, 0),
            }
        }
        None => (stem.to_string(), None, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_names_numbered_by_windows() {
        let names = ["shot (10).png", "shot (2).png", "shot (1).png"];
        let report = order_frame_names(names).unwrap();
        let ordered: Vec<_> = report.frames.iter().map(|f| &f.source_name).collect();
        assert_eq!(ordered, ["shot (1).png", "shot (2).png", "shot (10).png"]);
        assert!(!report.mixed_prefixes);
    }

    #[test]
    fn orders_frames_numerically_independent_of_input_order() {
        let input = vec!["frame_10.png", "frame_2.png", "frame_1.png", "trim.txt"];
        let report = order_frame_names(input).expect("should order frames");
        let ordered: Vec<&str> = report
            .frames
            .iter()
            .map(|f| f.source_name.as_str())
            .collect();
        assert_eq!(ordered, vec!["frame_1.png", "frame_2.png", "frame_10.png"]);
        assert!(report.inconsistent_padding);
        assert!(report.has_numbering_gaps);
    }

    #[test]
    fn rejects_duplicate_logical_frame_numbers() {
        let input = vec!["001.png", "01.png"];
        let err = order_frame_names(input).unwrap_err();
        assert!(err.to_string().contains("duplicate logical frame index"));
    }

    #[test]
    fn oversized_numbers_are_names_not_errors() {
        let report = order_frame_names(["9999999999999999999999.png", "1.png"]).unwrap();
        assert_eq!(report.frames[0].source_name, "1.png");
        assert_eq!(report.frames[1].numeric_index, None);
        // Adjacent to the integer limit must not overflow gap detection.
        order_frame_names(["18446744073709551615.png", "1.png"]).unwrap();
    }

    #[test]
    fn warnings_are_deterministic_and_hidden_files_are_skipped() {
        let first = order_frame_names(["b_1.png", "a_1.png", "c_1.png"]).unwrap();
        for _ in 0..8 {
            let again = order_frame_names(["c_1.png", "b_1.png", "a_1.png"]).unwrap();
            assert_eq!(first.warnings, again.warnings);
        }
        assert!(!is_frame_file_name("._00000.png"));
        assert!(is_frame_file_name("00000.PNG"));
    }

    #[test]
    fn generates_zero_padded_normalized_names() {
        assert_eq!(normalized_frame_name(0, 120, FrameFormat::Png), "00000.png");
        assert_eq!(
            normalized_frame_name(42, 120, FrameFormat::Jpeg),
            "00042.jpg"
        );
    }
}
