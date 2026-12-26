// Adapted from Zeron b0e62255 composer.rs, Copyright 2026 Wing, MIT.
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;
/// A chip is a compact identity, with the complete path available in its tooltip.
/// Truncate by grapheme so emoji and combining marks remain intact.
fn compact_chip_label(label: &str) -> String {
    compact_chip_label_with_limit(label, 32)
}

fn compact_chip_label_with_limit(label: &str, limit: usize) -> String {
    let graphemes: Vec<_> = label.graphemes(true).collect();
    if graphemes.len() <= limit {
        return label.to_string();
    }
    format!(
        "{}…{}",
        graphemes[..limit - 14].concat(),
        graphemes[graphemes.len() - 12..].concat()
    )
}

/// Preserve distinctions established by path disambiguation when shortening.
pub(super) fn compact_chip_labels(labels: &[String]) -> Vec<String> {
    let mut shortened: Vec<_> = labels
        .iter()
        .map(|label| compact_chip_label(label))
        .collect();
    let mut limit = 32usize;
    loop {
        let mut distinct: HashMap<&str, std::collections::HashSet<&str>> = HashMap::new();
        for (shown, full) in shortened.iter().zip(labels) {
            distinct.entry(shown).or_default().insert(full);
        }
        let ambiguous: Vec<_> = shortened
            .iter()
            .enumerate()
            .filter_map(|(ix, shown)| (distinct[shown.as_str()].len() > 1).then_some(ix))
            .collect();
        if ambiguous.is_empty() {
            return shortened;
        }
        limit = limit.saturating_mul(2);
        for ix in ambiguous {
            shortened[ix] = compact_chip_label_with_limit(&labels[ix], limit);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_chip_labels_keep_graphemes_and_full_source_identity() {
        let label = "ä".repeat(48) + ".rs";
        let shown = compact_chip_label(&label);
        assert_eq!(shown.graphemes(true).count(), 31);
        assert!(shown.ends_with(".rs"));
    }
    #[test]
    fn chip_labels_stay_compact_for_repeats_and_distinct_after_truncation() {
        let left = format!("{}alpha{}", "x".repeat(20), "tail".repeat(8));
        let right = format!("{}bravo{}", "x".repeat(20), "tail".repeat(8));
        assert_eq!(compact_chip_label(&left), compact_chip_label(&right));
        let shown = compact_chip_labels(&[left.clone(), right, left]);
        assert_ne!(shown[0], shown[1]);
        assert_eq!(shown[0], shown[2]);
    }
}
