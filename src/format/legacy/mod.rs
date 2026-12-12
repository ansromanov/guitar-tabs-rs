//! Readers for the legacy Guitar Pro binary formats: GP3, GP4 and GP5.
//!
//! The three share one layout family -- a version string, score information,
//! measure headers, track headers, then the measures -- so one parser serves
//! all of them and branches on the version where the layouts differ. Each
//! format is still its own adapter behind its own Cargo feature, and an
//! adapter only claims files of its own major version.
//!
//! Strings are decoded as Windows-1252, the code page these files use.
//!
//! What the model has no place for is not silently lost: [`read_with_report`]
//! returns the dropped items alongside the document, counted by kind.

mod beats;
mod cursor;
pub mod fixture;
mod header;

use std::collections::BTreeMap;

use crate::error::{Error, Result};
use crate::format::ReadFormat;
use crate::model::*;
use cursor::Cursor;
use header::{sniff_version, Version};

pub use super::Dropped;

/// Counts of dropped content, by kind.
#[derive(Default)]
pub(crate) struct Losses(BTreeMap<&'static str, usize>);

impl Losses {
    pub(crate) fn add(&mut self, what: &'static str) {
        self.add_n(what, 1);
    }

    pub(crate) fn add_n(&mut self, what: &'static str, n: usize) {
        if n > 0 {
            *self.0.entry(what).or_default() += n;
        }
    }

    fn into_report(self) -> Vec<Dropped> {
        self.0
            .into_iter()
            .map(|(what, count)| Dropped { what, count })
            .collect()
    }
}

/// Reads a GP3, GP4 or GP5 file of any minor version, and reports what was dropped.
///
/// # Errors
///
/// Returns [`Error::Malformed`] if the bytes are not a legacy Guitar Pro file or end early.
pub fn read_with_report(bytes: &[u8]) -> Result<(Document, Vec<Dropped>)> {
    let mut lost = Losses::default();
    let doc = parse(bytes, &mut lost)?;
    Ok((doc, lost.into_report()))
}

fn parse(bytes: &[u8], lost: &mut Losses) -> Result<Document> {
    let mut c = Cursor::new(bytes);
    let v = header::read_version(&mut c)?;
    if !(3..=5).contains(&v.major) {
        return Err(Error::Malformed(format!(
            "unsupported Guitar Pro {}.{:02}",
            v.major, v.minor
        )));
    }
    let song = header::read_song(&mut c, v, lost)?;
    let headers = header::read_measure_headers(&mut c, v, &song, lost)?;
    let tracks = header::read_tracks(&mut c, v, &song, lost)?;
    let measures = beats::read_measures(&mut c, v, &song, &headers, &tracks, lost)?;
    Ok(assemble(song, &headers, &tracks, measures))
}

fn assemble(
    song: header::Song,
    headers: &[header::MeasureHeader],
    tracks: &[header::TrackHeader],
    measures: beats::Measures,
) -> Document {
    let track_count = tracks.len();
    let mixer = |channel: Option<usize>| channel.and_then(|i| song.channels.get(i)).copied();
    let level = |byte: u8| (f64::from(byte) * 8.0 - 1.0).clamp(0.0, 127.0) / 127.0;
    let mut doc = Document {
        title: song.title.clone(),
        artist: song.artist.clone(),
        key: headers.first().and_then(|h| h.key).map_or_else(
            || key_signature(song.key, false),
            |(f, minor)| key_signature(f, minor),
        ),
        ..Document::default()
    };
    for (t, track) in tracks.iter().enumerate() {
        let channel = mixer(track.channel);
        doc.tracks.push(Track {
            id: u32::try_from(t).unwrap_or(u32::MAX),
            name: track.name.clone(),
            color: Some(track.color),
            tuning: if track.percussion {
                Vec::new()
            } else {
                track.tuning.iter().rev().copied().collect()
            },
            midi_program: channel.map(|c| c.instrument.max(0)),
            midi_channel: track.channel.and_then(|i| i32::try_from(i % 16).ok()),
            pan: channel.map(|c| level(c.balance)),
            volume: channel.map(|c| level(c.volume)),
            mute: track.mute,
            solo: track.solo,
            percussion_articulations: Vec::new(),
            generator_metadata: None,
            capo: track.capo,
        });
    }
    let mut bars: Vec<Vec<Option<Bar>>> = measures
        .bars
        .into_iter()
        .map(|per_track| per_track.into_iter().map(Some).collect())
        .collect();
    for (m, h) in headers.iter().enumerate() {
        let mut bar_ids = Vec::with_capacity(track_count);
        for (t, track) in tracks.iter().enumerate() {
            let id = m * track_count + t;
            let Some(mut bar) = bars
                .get_mut(t)
                .and_then(|b| b.get_mut(m))
                .and_then(Option::take)
            else {
                continue;
            };
            bar.id = u32::try_from(id).unwrap_or(u32::MAX);
            bar.clef = Some(clef(track).to_string());
            bar_ids.push(i32::try_from(id).unwrap_or(i32::MAX));
            if track.percussion {
                collect_articulations(&mut doc.tracks[t], &bar);
            }
            doc.bars.push(bar);
        }
        doc.master_bars.push(MasterBar {
            index: m,
            time: h.time,
            section: h.marker.clone(),
            double_bar: h.double_bar,
            bar_ids,
            repeat_start: h.repeat_start,
            repeat_end: h.repeat_end,
            alternate_ending: h.alternate,
            direction: h.direction.map(str::to_string),
        });
    }
    if let Some((track, lines)) = song.lyrics {
        doc.lyrics.entry(doc.tracks[track].id).or_default().lines = lines;
    }
    doc.tempo_map = tempo_map(song.tempo, &measures.tempo_changes);
    doc
}

fn clef(track: &header::TrackHeader) -> &'static str {
    if track.percussion {
        "Neutral"
    } else if track.tuning.iter().all(|pitch| *pitch < 48) {
        "F4"
    } else {
        "G2"
    }
}

fn collect_articulations(track: &mut Track, bar: &Bar) {
    for note in bar
        .voices
        .iter()
        .flat_map(|v| &v.beats)
        .flat_map(|b| &b.notes)
    {
        let Some(midi) = note.articulation else {
            continue;
        };
        if track
            .percussion_articulations
            .iter()
            .all(|a| a.raw_id != midi)
        {
            if let Some(mapping) = crate::percussion::articulation(midi, midi) {
                track.percussion_articulations.push(mapping);
            }
        }
    }
}

fn key_signature(fifths: i32, minor: bool) -> Option<KeySignature> {
    (-7..=7).contains(&fifths).then(|| KeySignature {
        // each sharp raises the major tonic by a fifth: C G D A E B F# C#;
        // the relative minor sits a minor third (9 semitones) above
        tonic: i8::try_from((fifths * 7 + if minor { 9 } else { 0 }).rem_euclid(12)).unwrap_or(0),
        minor,
    })
}

fn tempo_map(opening: i32, changes: &[(usize, f64)]) -> Vec<TempoChange> {
    let mut map: Vec<TempoChange> = Vec::new();
    let mut push = |at_bar: usize, bpm: f64| {
        if bpm <= 0.0 {
            return;
        }
        if let Some(last) = map.last_mut().filter(|last| last.at_bar == at_bar) {
            last.bpm = bpm;
        } else if map.last().is_none_or(|last| last.bpm != bpm) {
            map.push(TempoChange {
                at_bar,
                bpm,
                linear: false,
            });
        }
    };
    push(0, f64::from(opening));
    for (bar, bpm) in changes {
        push(*bar, *bpm);
    }
    map
}

macro_rules! legacy_adapter {
    ($(#[$meta:meta])* $feature:literal, $name:ident, $label:literal, $major:literal) => {
        $(#[$meta])*
        #[cfg(feature = $feature)]
        #[derive(Debug, Clone, Copy, Default)]
        pub struct $name;

        #[cfg(feature = $feature)]
        impl ReadFormat for $name {
            const NAME: &'static str = $label;

            fn detect(bytes: &[u8]) -> bool {
                sniff_version(bytes).is_some_and(|v: Version| v.major == $major)
            }

            fn read(bytes: &[u8]) -> Result<Document> {
                if !Self::detect(bytes) {
                    return Err(Error::Malformed(concat!("not a Guitar Pro ", $major, " file").into()));
                }
                read_with_report(bytes).map(|(doc, _)| doc)
            }
        }
    };
}

legacy_adapter!(
    /// Guitar Pro 3 files (`.gp3`).
    "gp3",
    Gp3,
    "gp3",
    3
);
legacy_adapter!(
    /// Guitar Pro 4 files (`.gp4`).
    "gp4",
    Gp4,
    "gp4",
    4
);
legacy_adapter!(
    /// Guitar Pro 5 files (`.gp5`, versions 5.00 and 5.10).
    "gp5",
    Gp5,
    "gp5",
    5
);

#[cfg(test)]
#[path = "mod_test.rs"]
mod tests;
