//! Compares a generated document with a caller-supplied reference document.
//!
//! The comparison reports plain numbers about two written tracks: how much of
//! their rhythm vocabulary they share, how their playing techniques are
//! distributed, where their pitches sit, and how many notes each bar carries.
//! No threshold or target is compiled in. The caller decides what a given
//! number means, and supplies the reference.
//!
//! Percussion tracks are rejected: register is pitch-based, and a drum
//! kit has no pitch range to compare.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::generation::rhythm_profile::{extract_rhythm_cells_tolerant, RhythmProfileError};
use crate::model::{sounding_pitch, Document, Note, Technique, Track};

/// Which tracks to compare and the rhythm grid to compare them on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompareOptions {
    /// Zero-based track of the result document.
    pub result_track: usize,
    /// Zero-based track of the reference document.
    pub reference_track: usize,
    /// Rhythm-cell resolution, in steps per quarter note. Must be positive.
    pub steps_per_quarter: u32,
}

impl Default for CompareOptions {
    /// First track of each document, sixteenth-note grid.
    fn default() -> Self {
        Self {
            result_track: 0,
            reference_track: 0,
            steps_per_quarter: 4,
        }
    }
}

/// Why two documents could not be compared.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CompareError {
    /// A selected track does not exist.
    #[error("{side} track {track} is outside a document with {tracks} tracks")]
    MissingTrack {
        /// `"result"` or `"reference"`.
        side: &'static str,
        /// Requested zero-based track index.
        track: usize,
        /// Number of tracks in that document.
        tracks: usize,
    },
    /// A selected track is percussion, which has no pitch range to compare.
    #[error("{side} track {track} is percussion and cannot be compared by pitch")]
    Percussion {
        /// `"result"` or `"reference"`.
        side: &'static str,
        /// The percussion track index.
        track: usize,
    },
    /// The rhythm cells of one side could not be measured.
    #[error("{side} rhythm cannot be measured: {source}")]
    Rhythm {
        /// `"result"` or `"reference"`.
        side: &'static str,
        /// The underlying measurement failure.
        source: RhythmProfileError,
    },
}

/// Lowest, highest and mean sounding MIDI pitch of one track.
///
/// All fields are `None` when the track has no pitched note.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PitchRange {
    /// Lowest sounding MIDI pitch.
    pub min: Option<i32>,
    /// Highest sounding MIDI pitch.
    pub max: Option<i32>,
    /// Mean sounding MIDI pitch.
    pub mean: Option<f64>,
}

/// Share of a track's notes carrying one technique, for both sides.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TechniqueShare {
    /// Fraction of result notes with the technique, `0.0..=1.0`.
    pub result: f64,
    /// Fraction of reference notes with the technique, `0.0..=1.0`.
    pub reference: f64,
}

/// Plain-number comparison of a result track with a reference track.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    /// Jaccard similarity of the sets of per-bar rhythm cells, `0.0..=1.0`.
    /// Two tracks without any bars count as identical (`1.0`).
    /// Cells mark palm-muted steps, so adding or removing palm mutes also
    /// lowers this, not only the technique numbers.
    pub rhythm_cell_overlap: f64,
    /// For every technique present on either side, its share of notes, keyed by
    /// a stable lowercase name such as `palm_mute`. A note counts once per
    /// technique kind.
    pub technique_shares: BTreeMap<String, TechniqueShare>,
    /// Total variation distance between the two technique distributions
    /// (each normalised over its own technique occurrences): `0.0` when
    /// identical, `1.0` when disjoint or when only one side uses techniques.
    pub technique_distance: f64,
    /// PitchRange of the result track.
    pub result_register: PitchRange,
    /// PitchRange of the reference track.
    pub reference_register: PitchRange,
    /// Overlap of the two `[min, max]` pitch ranges divided by their union,
    /// `0.0..=1.0`; `0.0` if either side has no pitched note.
    pub register_overlap: f64,
    /// Notes per bar over the whole track, result side.
    pub result_density: f64,
    /// Notes per bar over the whole track, reference side.
    pub reference_density: f64,
    /// Notes per bar for each section label, as `(result, reference)`. A bar
    /// belongs to the section whose marker last started at or before it; bars
    /// before the first marker belong to no section. A label found on one
    /// side only reports `0.0` for the other. Empty when neither side has
    /// section markers.
    pub section_density: BTreeMap<String, (f64, f64)>,
}

/// Compares `result` with `reference` on the tracks chosen in `options`.
///
/// Deterministic; holds no targets. Percussion tracks are rejected.
///
/// # Errors
///
/// Returns [`CompareError::MissingTrack`] for an out-of-range track index,
/// [`CompareError::Percussion`] for a percussion track, and
/// [`CompareError::Rhythm`] if `steps_per_quarter` is zero or a bar has no data
/// for the track. Bars whose timing is off the grid, incomplete or overfull are
/// left out of the rhythm-cell sets rather than failing the comparison.
pub fn compare(
    result: &Document,
    reference: &Document,
    options: &CompareOptions,
) -> Result<Comparison, CompareError> {
    let result_track = select(result, options.result_track, "result")?;
    let reference_track = select(reference, options.reference_track, "reference")?;
    let left = rhythm_set(result, options.result_track, options, "result")?;
    let right = rhythm_set(reference, options.reference_track, options, "reference")?;
    let (shares, distance) = techniques(
        result,
        options.result_track,
        reference,
        options.reference_track,
    );
    let result_register = register(result_track, &track_notes(result, options.result_track));
    let reference_register = register(
        reference_track,
        &track_notes(reference, options.reference_track),
    );
    let mut section_density = BTreeMap::new();
    let (rs, rb) = section_counts(result, options.result_track);
    let (fs, fb) = section_counts(reference, options.reference_track);
    for label in rs.keys().chain(fs.keys()) {
        let a = per_bar(
            rs.get(label).copied().unwrap_or(0),
            rb.get(label).copied().unwrap_or(0),
        );
        let b = per_bar(
            fs.get(label).copied().unwrap_or(0),
            fb.get(label).copied().unwrap_or(0),
        );
        section_density.insert(label.clone(), (a, b));
    }
    Ok(Comparison {
        rhythm_cell_overlap: jaccard(&left, &right),
        technique_shares: shares,
        technique_distance: distance,
        register_overlap: register_overlap(&result_register, &reference_register),
        result_register,
        reference_register,
        result_density: per_bar(
            total_notes(result, options.result_track),
            result.master_bars.len(),
        ),
        reference_density: per_bar(
            total_notes(reference, options.reference_track),
            reference.master_bars.len(),
        ),
        section_density,
    })
}

fn select<'a>(
    doc: &'a Document,
    index: usize,
    side: &'static str,
) -> Result<&'a Track, CompareError> {
    let track = doc.tracks.get(index).ok_or(CompareError::MissingTrack {
        side,
        track: index,
        tracks: doc.tracks.len(),
    })?;
    if track.tuning.is_empty() || track.tuning.iter().all(|pitch| *pitch == 0) {
        return Err(CompareError::Percussion { side, track: index });
    }
    Ok(track)
}

/// Rhythm cells (malformed bars skipped) with the track prefix removed, so tracks at different
/// positions in their documents can match.
fn rhythm_set(
    doc: &Document,
    track: usize,
    options: &CompareOptions,
    side: &'static str,
) -> Result<BTreeSet<String>, CompareError> {
    let extraction = extract_rhythm_cells_tolerant(doc, &[track], options.steps_per_quarter)
        .map_err(|source| CompareError::Rhythm { side, source })?;
    Ok(extraction
        .cells
        .into_iter()
        .map(|cell| {
            cell.encoding
                .split('|')
                .map(|voice| voice.find('v').map_or(voice, |at| &voice[at..]))
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect())
}

fn jaccard(left: &BTreeSet<String>, right: &BTreeSet<String>) -> f64 {
    let union = left.union(right).count();
    if union == 0 {
        return 1.0;
    }
    left.intersection(right).count() as f64 / union as f64
}

/// Notes of each master bar for one track, in bar order.
fn bar_notes(doc: &Document, track: usize) -> Vec<Vec<&Note>> {
    doc.master_bars
        .iter()
        .map(|master| {
            let Some(id) = master.bar_ids.get(track) else {
                return Vec::new();
            };
            doc.bars
                .iter()
                .find(|bar| i64::from(bar.id) == i64::from(*id))
                .map(|bar| {
                    bar.voices
                        .iter()
                        .flat_map(|voice| voice.beats.iter().flat_map(|beat| beat.notes.iter()))
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

fn track_notes(doc: &Document, track: usize) -> Vec<&Note> {
    bar_notes(doc, track).into_iter().flatten().collect()
}

fn total_notes(doc: &Document, track: usize) -> usize {
    track_notes(doc, track).len()
}

fn per_bar(notes: usize, bars: usize) -> f64 {
    if bars == 0 {
        0.0
    } else {
        notes as f64 / bars as f64
    }
}

/// Note and bar counts per section label.
fn section_counts(
    doc: &Document,
    track: usize,
) -> (BTreeMap<String, usize>, BTreeMap<String, usize>) {
    let mut notes = BTreeMap::new();
    let mut bars = BTreeMap::new();
    let mut current: Option<&str> = None;
    for (master, in_bar) in doc.master_bars.iter().zip(bar_notes(doc, track)) {
        if let Some(label) = master.section.as_deref() {
            current = Some(label);
        }
        if let Some(label) = current {
            *notes.entry(label.to_string()).or_insert(0) += in_bar.len();
            *bars.entry(label.to_string()).or_insert(0) += 1;
        }
    }
    (notes, bars)
}

fn technique_name(technique: &Technique) -> &'static str {
    match technique {
        Technique::PalmMute => "palm_mute",
        Technique::Dead => "dead",
        Technique::Accent => "accent",
        Technique::Ghost => "ghost",
        Technique::Staccato => "staccato",
        Technique::LetRing => "let_ring",
        Technique::TieOrigin => "tie_origin",
        Technique::TieDestination => "tie_destination",
        Technique::Vibrato => "vibrato",
        Technique::Tapped => "tapped",
        Technique::HammerOrigin => "hammer_origin",
        Technique::HammerDestination => "hammer_destination",
        Technique::Slide { .. } => "slide",
        Technique::Bend { .. } => "bend",
        Technique::Harmonic { .. } => "harmonic",
        Technique::Grace { .. } => "grace",
    }
}

/// Count of notes per technique kind, and the number of notes.
fn technique_counts(doc: &Document, track: usize) -> (BTreeMap<&'static str, usize>, usize) {
    let notes = track_notes(doc, track);
    let mut counts = BTreeMap::new();
    for note in &notes {
        let kinds: BTreeSet<&'static str> = note.techniques.iter().map(technique_name).collect();
        for kind in kinds {
            *counts.entry(kind).or_insert(0) += 1;
        }
    }
    (counts, notes.len())
}

fn techniques(
    result: &Document,
    result_track: usize,
    reference: &Document,
    reference_track: usize,
) -> (BTreeMap<String, TechniqueShare>, f64) {
    let (left, left_notes) = technique_counts(result, result_track);
    let (right, right_notes) = technique_counts(reference, reference_track);
    let names: BTreeSet<&'static str> = left.keys().chain(right.keys()).copied().collect();
    let shares = names
        .iter()
        .map(|name| {
            let share = TechniqueShare {
                result: per_bar(left.get(name).copied().unwrap_or(0), left_notes),
                reference: per_bar(right.get(name).copied().unwrap_or(0), right_notes),
            };
            ((*name).to_string(), share)
        })
        .collect();
    let left_total: usize = left.values().sum();
    let right_total: usize = right.values().sum();
    let distance = match (left_total, right_total) {
        (0, 0) => 0.0,
        (0, _) | (_, 0) => 1.0,
        _ => {
            names
                .iter()
                .map(|name| {
                    let a = left.get(name).copied().unwrap_or(0) as f64 / left_total as f64;
                    let b = right.get(name).copied().unwrap_or(0) as f64 / right_total as f64;
                    (a - b).abs()
                })
                .sum::<f64>()
                / 2.0
        }
    };
    (shares, distance)
}

fn register(track: &Track, notes: &[&Note]) -> PitchRange {
    let pitches: Vec<i32> = notes
        .iter()
        .filter_map(|note| {
            note.midi.or_else(|| match (note.string, note.fret) {
                (Some(string), Some(fret)) => sounding_pitch(&track.tuning, string, fret),
                _ => None,
            })
        })
        .collect();
    PitchRange {
        min: pitches.iter().copied().min(),
        max: pitches.iter().copied().max(),
        mean: (!pitches.is_empty())
            .then(|| pitches.iter().map(|p| f64::from(*p)).sum::<f64>() / pitches.len() as f64),
    }
}

fn register_overlap(left: &PitchRange, right: &PitchRange) -> f64 {
    let (Some(a_min), Some(a_max), Some(b_min), Some(b_max)) =
        (left.min, left.max, right.min, right.max)
    else {
        return 0.0;
    };
    let union = a_max.max(b_max) - a_min.min(b_min);
    if union == 0 {
        return 1.0;
    }
    let overlap = (a_max.min(b_max) - a_min.max(b_min)).max(0);
    f64::from(overlap) / f64::from(union)
}

#[cfg(test)]
#[path = "compare_test.rs"]
mod tests;
