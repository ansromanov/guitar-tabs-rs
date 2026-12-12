//! The `<Track>` element of a regenerated track.
//!
//! Guitar Pro reads a track's instrument from `<InstrumentSet>` and expects the
//! elements it writes alongside it (sound path, playback state, staff
//! properties). A track with an instrument set but without those makes
//! Guitar Pro hang or crash on open, and a track without an instrument set at
//! all shows each note's MIDI number as its fret. So each regenerated track is
//! written from a template that Guitar Pro itself produced, with the
//! document's values filled in.

use std::sync::OnceLock;

use crate::model::Track;

/// One Guitar Pro track template and the values a track without its own
/// setting gets.
struct Template {
    xml: &'static str,
    program: i32,
    color: (u8, u8, u8),
    /// The 16 channel-strip parameters; 11 is pan, 12 is volume.
    parameters: [&'static str; 16],
}

const DISTORTION: Template = Template {
    xml: include_str!("templates/guitar.xml"),
    program: 30,
    color: (255, 0, 0),
    parameters: [
        "0.5", "0.5", "0.5", "0.5", "0.5", "0.5", "0.5", "0.5", "0.5", "0", "0.5", "0.5", "0.76",
        "0.5", "0.5", "0.5",
    ],
};

const CLEAN: Template = Template {
    xml: include_str!("templates/clean.xml"),
    program: 27,
    ..DISTORTION
};

const BASS: Template = Template {
    xml: include_str!("templates/bass.xml"),
    program: 34,
    color: (255, 255, 0),
    parameters: [
        "0.56", "0.62", "0.56", "0.62", "0.68", "0.5", "0.625", "0.18", "0.565", "0", "0.5", "0.5",
        "0.78", "0.5", "0.5", "0.5",
    ],
};

const DRUMS: Template = Template {
    xml: include_str!("templates/drums.xml"),
    program: 0,
    color: (0, 0, 255),
    parameters: [
        "0.605", "0.65", "0.845", "0.655", "0.865", "0.585", "0.62", "0.09", "0.57", "0", "0.5",
        "0.5", "0.8", "0.5", "0.5", "0.5",
    ],
};

/// Pitched tracks get MIDI channel pairs in the order Guitar Pro assigns them,
/// skipping the percussion channel.
const CHANNELS: [i32; 7] = [0, 2, 4, 6, 10, 12, 14];
const PERCUSSION_CHANNEL: i32 = 9;

/// Whether a track is a percussion staff: no tuning, or an all-zero one.
pub(super) fn is_percussion(track: &Track) -> bool {
    track.tuning.is_empty() || track.tuning.iter().all(|pitch| *pitch == 0)
}

/// Whether a pitched track is a bass: a bass program, or at most five strings
/// starting at or below B1.
fn is_bass(track: &Track) -> bool {
    matches!(track.midi_program, Some(32..=39))
        || (track.tuning.len() <= 5 && track.tuning.first().is_some_and(|low| *low <= 35))
}

fn template(track: &Track) -> &'static Template {
    if is_percussion(track) {
        &DRUMS
    } else if is_bass(track) {
        &BASS
    } else if matches!(track.midi_program, Some(24..=28)) {
        &CLEAN
    } else {
        &DISTORTION
    }
}

/// MIDI output note of each articulation of the template drum kit, in the
/// order a note's `<InstrumentArticulation>` counts them.
pub(super) fn kit() -> &'static [i32] {
    static KIT: OnceLock<Vec<i32>> = OnceLock::new();
    KIT.get_or_init(|| {
        DRUMS
            .xml
            .split("<OutputMidiNumber>")
            .skip(1)
            .filter_map(|rest| rest.split('<').next()?.parse().ok())
            .collect()
    })
}

/// The first template kit articulation that plays `midi`.
pub(super) fn kit_slot(midi: i32) -> Option<i32> {
    kit()
        .iter()
        .position(|m| *m == midi)
        .and_then(|i| i32::try_from(i).ok())
}

/// The template kit articulation a drum note is written with.
///
/// The note's own index is kept when it already plays the same pitch in the
/// template kit (a file written from this template); otherwise the note's
/// pitch, or the pitch its index plays in the track's source kit, picks the
/// first template articulation for that pitch. A pitch the template kit does
/// not play gets no articulation: any index would sound another drum.
pub(super) fn drum_articulation(
    track: &Track,
    articulation: Option<i32>,
    midi: Option<i32>,
) -> Option<i32> {
    let source_midi = articulation.and_then(|index| {
        track
            .percussion_articulations
            .iter()
            .find(|a| a.raw_id == index)
            .map(|a| i32::from(a.midi))
    });
    let Some(pitch) = midi.or(source_midi).or(articulation) else {
        return articulation;
    };
    let keeps_index = articulation
        .and_then(|index| usize::try_from(index).ok())
        .is_some_and(|index| kit().get(index) == Some(&pitch));
    if keeps_index {
        articulation
    } else {
        kit_slot(pitch)
    }
}

/// The whole `<Track>` element. `pitched_index` counts the pitched tracks
/// before this one; name, metadata and lyrics are already XML.
pub(super) fn track_xml(
    track: &Track,
    pitched_index: usize,
    name: &str,
    metadata: &str,
    lyrics: &str,
) -> String {
    let template = template(track);
    let percussion = is_percussion(track);
    let primary = track.midi_channel.unwrap_or(if percussion {
        PERCUSSION_CHANNEL
    } else {
        CHANNELS[pitched_index % CHANNELS.len()]
    });
    // The next channel, unless that is the percussion channel or past 15.
    let secondary = match primary + 1 {
        next if percussion || next == PERCUSSION_CHANNEL || next > 15 => primary,
        next => next,
    };
    let (r, g, b) = track.color.unwrap_or(template.color);
    let mut parameters: Vec<String> = template
        .parameters
        .iter()
        .map(|p| (*p).to_string())
        .collect();
    if let Some(pan) = track.pan {
        parameters[11] = pan.to_string();
    }
    if let Some(volume) = track.volume {
        parameters[12] = volume.to_string();
    }
    let flags = format!(
        "{}{}",
        if track.mute { "<Mute/>" } else { "" },
        if track.solo { "<Solo/>" } else { "" }
    );
    let strings = if percussion { 6 } else { track.tuning.len() };
    let pitches = if percussion {
        "0 0 0 0 0 0".to_string()
    } else {
        track
            .tuning
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    };
    // One pass, so a value that itself contains `{{...}}` is left alone.
    let mut out = String::with_capacity(template.xml.len() + 256);
    let mut rest = template.xml;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find("}}")
            .map_or(rest.len(), |e| start + e + 2);
        match &rest[start..end] {
            "{{id}}" => out.push_str(&track.id.to_string()),
            "{{capo}}" => out.push_str(&track.capo.max(0).to_string()),
            "{{name}}" => out.push_str(name),
            "{{color}}" => out.push_str(&format!("{r} {g} {b}")),
            "{{metadata}}" => out.push_str(metadata),
            "{{lyrics}}" => out.push_str(lyrics),
            "{{parameters}}" => out.push_str(&parameters.join(" ")),
            "{{flags}}" => out.push_str(&flags),
            "{{program}}" => {
                out.push_str(&track.midi_program.unwrap_or(template.program).to_string())
            }
            "{{primary}}" => out.push_str(&primary.to_string()),
            "{{secondary}}" => out.push_str(&secondary.to_string()),
            "{{bitset}}" => out.push_str(&"0".repeat(strings)),
            "{{pitches}}" => out.push_str(&pitches),
            other => out.push_str(other),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[path = "instrument_test.rs"]
mod tests;
