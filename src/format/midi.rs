//! Standard MIDI file import and export.
//!
//! The MIDI codec does not parse tempo automation: imports skip SetTempo meta
//! events and leave `tempo_map` empty. Exports write the tempo map and the time
//! signatures on a conductor track (120 BPM when the document has none),
//! following the playback order, so repeats repeat their tempo too. Gradual
//! (`linear`) tempo changes are written as steps.
//! All voices of a bar sound together. Each track gets its name, program change and channel. Velocity follows the
//! written dynamic and the accent, ghost, dead and palm-mute techniques; a tie
//! destination extends the sounding note instead of striking it again.

use crate::error::{Error, Result};
use crate::format::{ReadFormat, WriteFormat};
use crate::model::{
    Bar, Beat, Document, MasterBar, Note, NoteValue, Rhythm, Technique, Track, Voice,
};
use std::collections::BTreeMap;

/// Standard MIDI file adapter using format 1 and 480 ticks per quarter.
#[derive(Debug, Clone, Copy, Default)]
pub struct Midi;

fn varint(mut value: u32) -> Vec<u8> {
    let mut bytes = vec![value as u8 & 0x7f];
    while {
        value >>= 7;
        value != 0
    } {
        bytes.push((value as u8 & 0x7f) | 0x80);
    }
    bytes.reverse();
    bytes
}
enum TrackEvent<'a> {
    Note([u8; 3]),
    Lyric(&'a str),
}
fn ticks(rhythm: Rhythm) -> u32 {
    let (n, d) = rhythm.as_fraction();
    (n.saturating_mul(1920) / d) as u32
}

fn rhythm_from_ticks(ticks: u32, division: u32) -> Result<Rhythm> {
    let denominator = division
        .checked_mul(4)
        .ok_or_else(|| Error::Malformed("MIDI time division is too large".into()))?;
    if ticks == 0 || denominator == 0 {
        return Err(Error::Malformed(
            "MIDI contains a zero-length rhythm".into(),
        ));
    }
    let divisor = gcd(ticks, denominator);
    let numerator = ticks / divisor;
    let denominator = denominator / divisor;
    let common = match (numerator, denominator) {
        (1, 1) => Some((NoteValue::Whole, 0, None)),
        (1, 2) => Some((NoteValue::Half, 0, None)),
        (3, 4) => Some((NoteValue::Half, 1, None)),
        (1, 4) => Some((NoteValue::Quarter, 0, None)),
        (3, 8) => Some((NoteValue::Quarter, 1, None)),
        (1, 8) => Some((NoteValue::Eighth, 0, None)),
        (3, 16) => Some((NoteValue::Eighth, 1, None)),
        (1, 12) => Some((NoteValue::Eighth, 0, Some((3, 2)))),
        (1, 16) => Some((NoteValue::Sixteenth, 0, None)),
        (1, 32) => Some((NoteValue::ThirtySecond, 0, None)),
        (1, 64) => Some((NoteValue::SixtyFourth, 0, None)),
        _ => None,
    };
    if let Some((value, dots, tuplet)) = common {
        return Ok(Rhythm {
            value,
            dots,
            tuplet,
        });
    }
    Ok(Rhythm {
        value: NoteValue::Whole,
        dots: 0,
        tuplet: Some((denominator, numerator)),
    })
}

fn gcd(mut left: u32, mut right: u32) -> u32 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left.max(1)
}

fn rest_beat(id: &mut u32, ticks: u32, division: u32) -> Result<Beat> {
    let beat = Beat {
        id: *id,
        rhythm: rhythm_from_ticks(ticks, division)?,
        notes: Vec::new(),
        dynamic: None,
    };
    *id = id.saturating_add(1);
    Ok(beat)
}

/// Like [`write()`], but fails on a master bar with a zero numerator or denominator in its meter.
///
/// # Errors
///
/// [`Error::Malformed`] when a master bar has an invalid meter.
pub fn try_write(doc: &Document) -> Result<Vec<u8>> {
    if doc
        .master_bars
        .iter()
        .any(|master| master.time.0 == 0 || master.time.1 == 0)
    {
        return Err(Error::Malformed("master bar has an invalid meter".into()));
    }
    Ok(write(doc))
}

/// Exports a deterministic format-1 MIDI file. Does not validate meters: use [`try_write`] for that.
pub fn write(doc: &Document) -> Vec<u8> {
    let mut output = b"MThd".to_vec();
    output.extend(6u32.to_be_bytes());
    output.extend(1u16.to_be_bytes());
    output.extend((doc.tracks.len() as u16 + 1).to_be_bytes());
    output.extend(480u16.to_be_bytes());
    let tempo = conductor_track(doc);
    output.extend(b"MTrk");
    output.extend((tempo.len() as u32).to_be_bytes());
    output.extend(tempo);
    for (track_index, track) in doc.tracks.iter().enumerate() {
        let channel = track.midi_channel.unwrap_or(0).clamp(0, 15) as u8;
        let mut absolute = Vec::new();
        let lyrics = doc.lyrics_by_beat(track_index);
        // Keyed by voice and pitch: a tie continues the note of its own voice only.
        let mut open_notes: BTreeMap<(usize, u8), usize> = BTreeMap::new();
        // Dynamic running at the end of the previous bar; marks apply to every voice from their position.
        let mut carried_velocity = 100u8;
        let mut cursor = 0;
        for master_index in crate::inspect::playback_order(doc) {
            let master = &doc.master_bars[master_index];
            let bar_id = *master.bar_ids.get(track_index).unwrap_or(&-1);
            if let Some(bar) = doc.bars.iter().find(|bar| bar.id == bar_id as u32) {
                let bar_start = cursor;
                let mut bar_end = cursor;
                let bar_dynamics = bar_dynamics(bar, bar_start);
                for (voice_index, voice) in bar.voices.iter().enumerate() {
                    cursor = bar_start;
                    for (beat_index, beat) in voice.beats.iter().enumerate() {
                        if let Some(verses) = lyrics.get(&(master_index, voice_index, beat_index)) {
                            absolute.extend(
                                verses
                                    .iter()
                                    .filter(|text| !text.is_empty())
                                    .map(|text| (cursor, TrackEvent::Lyric(text))),
                            );
                        }
                        let duration = ticks(beat.rhythm);
                        let base_velocity = bar_dynamics
                            .iter()
                            .take_while(|(at, _)| *at <= cursor)
                            .last()
                            .map_or(carried_velocity, |&(_, velocity)| velocity);
                        for note in &beat.notes {
                            let midi = note
                                .articulation
                                .and_then(|raw| {
                                    doc.tracks[track_index]
                                        .percussion_articulations
                                        .iter()
                                        .find(|mapping| mapping.raw_id == raw)
                                        .map(|mapping| mapping.midi)
                                        .or_else(|| crate::percussion::midi_note(raw))
                                })
                                .map(i32::from)
                                .or(note.midi)
                                .filter(|n| (0..=127).contains(n));
                            if let Some(midi) = midi {
                                let pitch = midi as u8;
                                let tied = note.techniques.contains(&Technique::TieDestination);
                                match open_notes.get(&(voice_index, pitch)) {
                                    // A tie continues the sounding note instead of striking it again.
                                    Some(&off) if tied && absolute[off].0 == cursor => {
                                        absolute[off].0 = cursor + duration;
                                    }
                                    _ => {
                                        absolute.push((
                                            cursor,
                                            TrackEvent::Note([
                                                0x90 | channel,
                                                pitch,
                                                note_velocity(base_velocity, &note.techniques),
                                            ]),
                                        ));
                                        absolute.push((
                                            cursor + duration,
                                            TrackEvent::Note([0x80 | channel, pitch, 0]),
                                        ));
                                        open_notes.insert((voice_index, pitch), absolute.len() - 1);
                                    }
                                }
                            }
                        }
                        cursor += duration;
                    }
                    bar_end = bar_end.max(cursor);
                }
                cursor = bar_end;
                if let Some(&(_, velocity)) = bar_dynamics.last() {
                    carried_velocity = velocity;
                }
            }
        }
        absolute.sort_by_key(|(at, event)| {
            (
                *at,
                match event {
                    TrackEvent::Note([status, ..]) => status & 0xf0,
                    TrackEvent::Lyric(_) => 0,
                },
            )
        });
        let mut events = Vec::new();
        let name = track.name.as_bytes();
        events.extend([0, 0xff, 0x03]);
        events.extend(varint(name.len() as u32));
        events.extend(name);
        if let Some(program) = track.midi_program.filter(|p| (0..=127).contains(p)) {
            events.extend([0, 0xc0 | channel, program as u8]);
        }
        let mut previous = 0;
        for (at, event) in absolute {
            events.extend(varint(at.saturating_sub(previous)));
            match event {
                TrackEvent::Note(bytes) => events.extend(bytes),
                TrackEvent::Lyric(text) => {
                    events.extend([0xff, 0x05]);
                    events.extend(varint(text.len() as u32));
                    events.extend(text.as_bytes());
                }
            }
            previous = at;
        }
        events.extend([0, 0xff, 0x2f, 0]);
        output.extend(b"MTrk");
        output.extend((events.len() as u32).to_be_bytes());
        output.extend(events);
    }
    output
}

/// Dynamic marks of a bar as (tick, velocity), sorted by tick, over all voices: a mark in one voice
/// sets the level for every voice from its position on, not before.
fn bar_dynamics(bar: &Bar, bar_start: u32) -> Vec<(u32, u8)> {
    let mut marks = Vec::new();
    for voice in &bar.voices {
        let mut at = bar_start;
        for beat in &voice.beats {
            if let Some(velocity) = beat.dynamic.as_deref().and_then(dynamic_velocity) {
                marks.push((at, velocity));
            }
            at += ticks(beat.rhythm);
        }
    }
    marks.sort_by_key(|&(at, _)| at);
    marks
}

/// MIDI velocity for a written dynamic mark.
fn dynamic_velocity(mark: &str) -> Option<u8> {
    Some(match mark.to_ascii_uppercase().as_str() {
        "PPP" => 20,
        "PP" => 33,
        "P" => 49,
        "MP" => 64,
        "MF" => 80,
        "F" => 96,
        "FF" => 112,
        "FFF" => 127,
        _ => return None,
    })
}

/// Velocity of one note: the running dynamic, shaped by ghost, dead, accent and palm mute. The order
/// is fixed (scaling marks first, then accent, then palm mute), whatever the order of `techniques`.
fn note_velocity(base: u8, techniques: &[Technique]) -> u8 {
    let has = |technique: Technique| techniques.contains(&technique);
    let mut velocity = i32::from(base);
    if has(Technique::Ghost) {
        velocity /= 2;
    }
    if has(Technique::Dead) {
        velocity = velocity * 2 / 5;
    }
    if has(Technique::Accent) {
        velocity += 20;
    }
    if has(Technique::PalmMute) {
        velocity -= 8;
    }
    velocity.clamp(1, 127) as u8
}

/// Tempo and time-signature meta events for the whole playback.
fn conductor_track(doc: &Document) -> Vec<u8> {
    let tempo_at = |bar: usize| {
        doc.tempo_map
            .iter()
            .filter(|change| change.at_bar <= bar)
            .max_by_key(|change| change.at_bar)
            .map_or(120.0, |change| change.bpm)
    };
    let mut events = Vec::new();
    let (mut cursor, mut last_tempo, mut last_time, mut last_event) = (0u32, 0.0, (0, 0), 0u32);
    for index in crate::inspect::playback_order(doc) {
        let master = &doc.master_bars[index];
        let bpm = tempo_at(index);
        // A MIDI time signature has a power-of-two denominator; other signatures (3/3, 4/6) get no
        // event, only their length in the cursor below.
        if master.time != last_time && master.time.0 > 0 && master.time.1.is_power_of_two() {
            events.extend(varint(cursor - last_event));
            events.extend([
                0xff,
                0x58,
                4,
                master.time.0 as u8,
                master.time.1.trailing_zeros() as u8,
                24,
                8,
            ]);
            (last_time, last_event) = (master.time, cursor);
        }
        if bpm != last_tempo {
            let micros = (60_000_000.0 / bpm.max(1.0)).round() as u32;
            events.extend(varint(cursor - last_event));
            events.extend([0xff, 0x51, 3]);
            events.extend(&micros.to_be_bytes()[1..]);
            (last_tempo, last_event) = (bpm, cursor);
        }
        // `try_write` rejects a zero denominator; max(1) only keeps a direct `write` from dividing by zero.
        cursor += master.time.0 * 1920 / master.time.1.max(1);
    }
    events.extend([0, 0xff, 0x2f, 0]);
    events
}

fn read_u32(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let v = bytes.get(*at..*at + 4)?.try_into().ok()?;
    *at += 4;
    Some(u32::from_be_bytes(v))
}
fn read_var(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let mut v = 0;
    for _ in 0..4 {
        let b = *bytes.get(*at)?;
        *at += 1;
        v = (v << 7) | u32::from(b & 0x7f);
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// The most bars [`read`] will build. A single late note in a tiny file otherwise asks for
/// millions of bars.
const MAX_BARS: usize = 10_000;

/// Imports note-on events from a standard MIDI file into one 4/4 track.
///
/// # Errors
///
/// Returns [`crate::Error::Malformed`] if the bytes lack an `MThd` header, the header or a track is
/// truncated or invalid, the time division is zero or SMPTE, an event is truncated, or the
/// resulting bar count or positions overflow. Returns [`crate::Error::LimitExceeded`] if the
/// last note falls in a bar beyond the 10 000th.
pub fn read(bytes: &[u8]) -> Result<Document> {
    if !bytes.starts_with(b"MThd") {
        return Err(Error::Malformed("missing MIDI header".into()));
    }
    let mut at = 4;
    let header_len = read_u32(bytes, &mut at)
        .ok_or_else(|| Error::Malformed("truncated MIDI header".into()))?
        as usize;
    if header_len < 6 || bytes.len() < at + header_len {
        return Err(Error::Malformed("invalid MIDI header".into()));
    }
    let _format = u16::from_be_bytes([bytes[at], bytes[at + 1]]);
    let tracks = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
    let division = u32::from(u16::from_be_bytes([bytes[at + 4], bytes[at + 5]]));
    if division == 0 || division & 0x8000 != 0 {
        return Err(Error::Malformed(
            "MIDI SMPTE or zero time division is not supported".into(),
        ));
    }
    at += header_len;
    let mut notes = Vec::new();
    let mut id = 0;
    let mut max_tick = 0;
    for _ in 0..tracks {
        if bytes.get(at..at + 4) != Some(b"MTrk") {
            break;
        }
        at += 4;
        let len = read_u32(bytes, &mut at)
            .ok_or_else(|| Error::Malformed("truncated MIDI track".into()))?
            as usize;
        let end = at
            .checked_add(len)
            .ok_or_else(|| Error::Malformed("MIDI track too large".into()))?;
        if end > bytes.len() {
            return Err(Error::Malformed("truncated MIDI track".into()));
        }
        let mut tick = 0;
        let mut running = 0;
        while at < end {
            tick += read_var(bytes, &mut at)
                .ok_or_else(|| Error::Malformed("invalid MIDI delta".into()))?;
            let mut status = *bytes
                .get(at)
                .ok_or_else(|| Error::Malformed("truncated MIDI event".into()))?;
            if status & 0x80 != 0 {
                at += 1;
                running = status;
            } else {
                status = running;
            }
            if status == 0xff {
                let _kind = *bytes
                    .get(at)
                    .ok_or_else(|| Error::Malformed("truncated MIDI meta".into()))?;
                at += 1;
                let n = read_var(bytes, &mut at)
                    .ok_or_else(|| Error::Malformed("invalid MIDI meta".into()))?
                    as usize;
                at = at.saturating_add(n);
            } else if status & 0xf0 == 0x90 || status & 0xf0 == 0x80 {
                let pitch = *bytes
                    .get(at)
                    .ok_or_else(|| Error::Malformed("truncated MIDI note".into()))?;
                let velocity = *bytes
                    .get(at + 1)
                    .ok_or_else(|| Error::Malformed("truncated MIDI note".into()))?;
                at += 2;
                if status & 0xf0 == 0x90 && velocity > 0 {
                    notes.push((tick, pitch, id));
                    id += 1;
                    max_tick = max_tick.max(tick);
                }
            } else {
                at = at.saturating_add(if status & 0xe0 == 0xc0 { 1 } else { 2 });
            }
        }
        at = end;
    }
    let scale = division
        .checked_mul(4)
        .ok_or_else(|| Error::Malformed("MIDI time division is too large".into()))?;
    let bars = usize::try_from(max_tick / scale + 1)
        .map_err(|_| Error::Malformed("MIDI contains too many bars".into()))?;
    if bars > MAX_BARS {
        return Err(Error::LimitExceeded {
            resource: "MIDI bars",
            limit: MAX_BARS,
        });
    }
    // Sorted once so each bar takes its notes as a slice rather than scanning them all.
    notes.sort_by_key(|(tick, _, _)| *tick);
    let mut bar_values = Vec::new();
    let mut bar_ids = Vec::new();
    for b in 0..bars {
        let bar_start = u32::try_from(b)
            .ok()
            .and_then(|index| index.checked_mul(scale))
            .ok_or_else(|| Error::Malformed("MIDI bar position is too large".into()))?;
        let bar_end = bar_start
            .checked_add(scale)
            .ok_or_else(|| Error::Malformed("MIDI bar end is too large".into()))?;
        let mut events = BTreeMap::<u32, Vec<Note>>::new();
        let first = notes.partition_point(|(tick, _, _)| *tick < bar_start);
        let last = notes.partition_point(|(tick, _, _)| *tick < bar_end);
        for (tick, pitch, note_id) in &notes[first..last] {
            events.entry(*tick).or_default().push(Note {
                id: *note_id,
                midi: Some(i32::from(*pitch)),
                string: None,
                fret: None,
                articulation: None,
                techniques: Vec::new(),
            });
        }
        let mut beats = Vec::new();
        let mut cursor = bar_start;
        let mut beat_id = id;
        let event_ticks = events.keys().copied().collect::<Vec<_>>();
        for (event_index, tick) in event_ticks.iter().copied().enumerate() {
            if tick > cursor {
                beats.push(rest_beat(&mut beat_id, tick - cursor, division)?);
            }
            let next_tick = event_ticks.get(event_index + 1).copied().unwrap_or(bar_end);
            let rhythm = rhythm_from_ticks(next_tick - tick, division)?;
            beats.push(Beat {
                id: beat_id,
                rhythm,
                notes: events.remove(&tick).unwrap_or_default(),
                dynamic: None,
            });
            beat_id = beat_id.saturating_add(1);
            cursor = next_tick;
        }
        if beats.is_empty() {
            beats.push(rest_beat(&mut beat_id, scale, division)?);
        }
        bar_ids.push(
            i32::try_from(b).map_err(|_| Error::Malformed("MIDI bar id is too large".into()))?,
        );
        bar_values.push(Bar {
            id: u32::try_from(b)
                .map_err(|_| Error::Malformed("MIDI bar id is too large".into()))?,
            clef: Some("G2".into()),
            voices: vec![Voice {
                id: u32::try_from(b)
                    .map_err(|_| Error::Malformed("MIDI voice id is too large".into()))?,
                beats,
            }],
        });
    }
    Ok(Document {
        title: "MIDI import".into(),
        artist: String::new(),
        tracks: vec![Track {
            id: 0,
            name: "MIDI".into(),
            color: None,
            tuning: vec![40, 45, 50, 55, 59, 64],
            midi_program: None,
            midi_channel: None,
            pan: None,
            volume: None,
            mute: false,
            solo: false,
            percussion_articulations: Vec::new(),
            generator_metadata: None,
            capo: 0,
        }],
        master_bars: (0..bars)
            .map(|i| MasterBar {
                index: i,
                time: (4, 4),
                section: None,
                double_bar: false,
                bar_ids: vec![bar_ids[i]],
                repeat_start: false,
                repeat_end: None,
                alternate_ending: 0,
                direction: None,
            })
            .collect(),
        bars: bar_values,
        tempo_map: Vec::new(),
        key: None,
        lyrics: Default::default(),
        source: None,
    })
}

#[cfg(test)]
#[path = "midi_test.rs"]
mod tests;

impl WriteFormat for Midi {
    const NAME: &'static str = "midi";
    fn write(doc: &Document) -> Result<Vec<u8>> {
        try_write(doc)
    }
}
impl ReadFormat for Midi {
    const NAME: &'static str = "midi";
    fn detect(bytes: &[u8]) -> bool {
        bytes.starts_with(b"MThd")
    }
    fn read(bytes: &[u8]) -> Result<Document> {
        read(bytes)
    }
}
