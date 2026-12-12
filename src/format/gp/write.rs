use crate::model::*;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
/// Guitar Pro reads section names only from CDATA; given a bare text node it
/// keeps the marker and discards the name. `]]>` has to be split across two
/// blocks, as any XML writer must.
fn cdata(s: &str) -> String {
    format!("<![CDATA[{}]]>", s.replace("]]>", "]]]]><![CDATA[>"))
}

/// Pitch names of the twelve semitones, spelled with sharps as Guitar Pro does.
const STEPS: [(&str, &str); 12] = [
    ("C", ""),
    ("C", "#"),
    ("D", ""),
    ("D", "#"),
    ("E", ""),
    ("F", ""),
    ("F", "#"),
    ("G", ""),
    ("G", "#"),
    ("A", ""),
    ("A", "#"),
    ("B", ""),
];

/// A `<Pitch>` as Guitar Pro writes it: octave is `midi / 12`, so MIDI 60 is C5.
/// `None` is the spelling of an unpitched (drum) note. `octave_shift` moves the
/// written pitch, as a track's transposition does for `TransposedPitch`.
pub(super) fn pitch_xml(midi: Option<i32>, octave_shift: i32) -> String {
    let (step, accidental, octave) = match midi {
        Some(midi) => {
            let (step, accidental) = STEPS[midi.rem_euclid(12) as usize];
            (step, accidental, midi.div_euclid(12) + octave_shift)
        }
        None => ("C", "", -1),
    };
    let accidental = if accidental.is_empty() {
        "<Accidental/>".to_string()
    } else {
        format!("<Accidental>{accidental}</Accidental>")
    };
    format!("<Pitch><Step>{step}</Step>{accidental}<Octave>{octave}</Octave></Pitch>")
}

/// The rests that fill an empty bar of `time`, longest first, as Guitar Pro
/// writes a bar without notes: one rest when a plain or dotted value fits.
pub(super) fn bar_rest((num, den): (u32, u32)) -> Vec<Rhythm> {
    const VALUES: [(NoteValue, u64); 7] = [
        (NoteValue::Whole, 64),
        (NoteValue::Half, 32),
        (NoteValue::Quarter, 16),
        (NoteValue::Eighth, 8),
        (NoteValue::Sixteenth, 4),
        (NoteValue::ThirtySecond, 2),
        (NoteValue::SixtyFourth, 1),
    ];
    let mut left = u64::from(num) * 64 / u64::from(den.max(1));
    let mut rests = Vec::new();
    while left > 0 {
        let Some(rest) = VALUES.iter().find_map(|(value, length)| {
            let dotted = length * 3 / 2;
            if *length > 1 && dotted <= left {
                left -= dotted;
                Some(Rhythm {
                    value: *value,
                    dots: 1,
                    tuplet: None,
                })
            } else if *length <= left {
                left -= length;
                Some(Rhythm::new(*value))
            } else {
                None
            }
        }) else {
            break;
        };
        rests.push(rest);
    }
    rests
}

// GP3-5 files hold five lines; GP7/8 writes as many `Line` elements as the model has, and the
// reader here accepts any number, so nothing is truncated.
fn track_lyrics_xml(lines: &[LyricLine]) -> String {
    let mut xml = String::from("<Lyrics dispatched=\"true\">");
    if lines.is_empty() {
        xml.push_str(&"<Line><Text><![CDATA[]]></Text><Offset>0</Offset></Line>".repeat(5));
    }
    for line in lines {
        xml.push_str(&format!(
            "<Line><Text>{}</Text><Offset>{}</Offset></Line>",
            cdata(&line.text),
            line.start_bar
        ));
    }
    xml.push_str("</Lyrics>");
    xml
}

/// Serialises a [`Document`] to a GPIF payload.
pub(crate) fn write(doc: &Document) -> String {
    // one entry per distinct rhythm, addressed by id
    let mut table: Vec<Rhythm> = Vec::new();
    let mut index_of = |r: Rhythm| -> usize {
        if let Some(i) = table.iter().position(|x| *x == r) {
            i
        } else {
            table.push(r);
            table.len() - 1
        }
    };

    let mut beats = String::new();
    let mut notes = String::new();
    let mut voices = String::new();
    let mut bars = String::new();
    let (mut bid, mut nid, mut vid) = (0u32, 0u32, 0u32);

    // Drum notes need their track's kit, so each bar is resolved to its track.
    let track_of_bar: std::collections::HashMap<u32, usize> = doc
        .master_bars
        .iter()
        .flat_map(|m| m.bar_ids.iter().enumerate())
        .filter(|(_, id)| **id >= 0)
        .map(|(track, id)| (*id as u32, track))
        .collect();
    let time_of_bar: std::collections::HashMap<u32, (u32, u32)> = doc
        .master_bars
        .iter()
        .flat_map(|m| m.bar_ids.iter().map(move |id| (*id, m.time)))
        .filter(|(id, _)| *id >= 0)
        .map(|(id, time)| (id as u32, time))
        .collect();
    let mut beat_lyrics = std::collections::HashMap::new();
    for track in 0..doc.tracks.len() {
        for ((bar, voice, beat), verses) in doc.lyrics_by_beat(track) {
            if let Some(&id) = doc
                .master_bars
                .get(bar)
                .and_then(|master| master.bar_ids.get(track))
            {
                if let Ok(id) = u32::try_from(id) {
                    beat_lyrics.insert((id, voice, beat), verses);
                }
            }
        }
    }

    for bar in &doc.bars {
        // A file may reference more bars per master bar than it has tracks.
        let track = track_of_bar.get(&bar.id).and_then(|t| doc.tracks.get(*t));
        let percussion_track = track.filter(|t| super::instrument::is_percussion(t));
        let mut voice_ids = Vec::new();
        for (voice_index, voice) in bar.voices.iter().enumerate() {
            let mut beat_ids = Vec::new();
            for (beat_index, beat) in voice.beats.iter().enumerate() {
                let mut note_ids = Vec::new();
                for n in &beat.notes {
                    let mut props = Vec::new();
                    if let Some(f) = n.fret {
                        props.push(format!(
                            "<Property name=\"Fret\"><Fret>{f}</Fret></Property>"
                        ));
                    }
                    if let Some(s) = n.string {
                        props.push(format!(
                            "<Property name=\"String\"><String>{s}</String></Property>"
                        ));
                    }
                    if let Some(m) = n.midi {
                        props.push(format!(
                            "<Property name=\"Midi\"><Number>{m}</Number></Property>"
                        ));
                    }
                    // Guitar Pro drops a note that lacks either pitch.
                    let sounding = if percussion_track.is_some() {
                        None
                    } else {
                        n.midi.or_else(|| {
                            let open = track?.tuning.get(usize::try_from(n.string?).ok()?)?;
                            Some(open + n.fret?)
                        })
                    };
                    let shift = i32::from(percussion_track.is_none());
                    props.push(format!(
                        "<Property name=\"ConcertPitch\">{}</Property>",
                        pitch_xml(sounding, 0)
                    ));
                    props.push(format!(
                        "<Property name=\"TransposedPitch\">{}</Property>",
                        pitch_xml(sounding, shift)
                    ));
                    let mut tie = (false, false);
                    for t in &n.techniques {
                        let property = match t {
                            Technique::PalmMute => {
                                "<Property name=\"PalmMuted\"><Enable/></Property>".to_string()
                            }
                            Technique::Dead => {
                                "<Property name=\"Muted\"><Enable/></Property>".to_string()
                            }
                            Technique::Tapped => {
                                "<Property name=\"Tapped\"><Enable/></Property>".to_string()
                            }
                            Technique::HammerOrigin => {
                                "<Property name=\"HopoOrigin\"><Enable/></Property>".to_string()
                            }
                            Technique::HammerDestination => {
                                "<Property name=\"HopoDestination\"><Enable/></Property>"
                                    .to_string()
                            }
                            Technique::LetRing => {
                                "<Property name=\"LetRing\"><Enable/></Property>".to_string()
                            }
                            Technique::TieOrigin => {
                                tie.0 = true;
                                String::new()
                            }
                            Technique::TieDestination => {
                                tie.1 = true;
                                String::new()
                            }
                            Technique::Slide { flags } => format!(
                                "<Property name=\"Slide\"><Flags>{flags}</Flags></Property>"
                            ),
                            Technique::Bend {
                                origin,
                                middle,
                                dest,
                            } => {
                                props.push(format!("<Property name=\"BendOriginValue\"><Float>{origin}</Float></Property>"));
                                props.push(format!("<Property name=\"BendMiddleValue\"><Float>{middle}</Float></Property>"));
                                props.push(format!("<Property name=\"BendDestinationValue\"><Float>{dest}</Float></Property>"));
                                "<Property name=\"Bended\"><Enable/></Property>".to_string()
                            }
                            Technique::Harmonic { kind, fret } => {
                                let k = match kind {
                                    HarmonicKind::Natural => "Natural",
                                    HarmonicKind::Artificial => "Artificial",
                                    HarmonicKind::Pinch => "Pinch",
                                    HarmonicKind::Tap => "Tap",
                                    HarmonicKind::Semi => "Semi",
                                    HarmonicKind::Feedback => "Feedback",
                                };
                                if let Some(v) = fret {
                                    props.push(format!("<Property name=\"HarmonicFret\"><HFret>{:.6}</HFret></Property>", f64::from(*v)));
                                }
                                format!(
                                    "<Property name=\"HarmonicType\"><HType>{k}</HType></Property>"
                                )
                            }
                            // notation-only marks carry no GPIF note property
                            Technique::Accent
                            | Technique::Ghost
                            | Technique::Staccato
                            | Technique::Vibrato => String::new(),
                            // a beat property, written on the `<Beat>` below
                            Technique::Grace { .. } => String::new(),
                        };
                        props.push(property);
                    }
                    // Guitar Pro keeps note properties sorted by name.
                    props.retain(|p| !p.is_empty());
                    props.sort();
                    let props = props.concat();
                    let tie = if tie.0 || tie.1 {
                        format!("<Tie origin=\"{}\" destination=\"{}\"/>", tie.0, tie.1)
                    } else {
                        String::new()
                    };
                    let vib = if n.techniques.contains(&Technique::Vibrato) {
                        "<Vibrato>Slight</Vibrato>"
                    } else {
                        ""
                    };
                    let articulation = match percussion_track {
                        Some(track) => {
                            super::instrument::drum_articulation(track, n.articulation, n.midi)
                        }
                        None => n.articulation,
                    };
                    let art = articulation
                        .map(|a| format!("<InstrumentArticulation>{a}</InstrumentArticulation>"))
                        .unwrap_or_default();
                    notes.push_str(&format!(
                        "<Note id=\"{nid}\">{vib}{tie}{art}<Properties>{props}</Properties></Note>"
                    ));
                    note_ids.push(nid.to_string());
                    nid += 1;
                }
                let r = index_of(beat.rhythm);
                let dyn_ = beat
                    .dynamic
                    .as_deref()
                    .map(|d| format!("<Dynamic>{}</Dynamic>", esc(d)))
                    .unwrap_or_default();
                let grace = beat
                    .notes
                    .iter()
                    .flat_map(|n| &n.techniques)
                    .find_map(|t| match t {
                        Technique::Grace { on_beat } => Some(*on_beat),
                        _ => None,
                    })
                    .map(|on_beat| {
                        let when = if on_beat { "OnBeat" } else { "BeforeBeat" };
                        format!("<GraceNotes>{when}</GraceNotes>")
                    })
                    .unwrap_or_default();
                let nrefs = if note_ids.is_empty() {
                    String::new()
                } else {
                    format!("<Notes>{}</Notes>", note_ids.join(" "))
                };
                beats.push_str(&format!(
                    "<Beat id=\"{bid}\">{dyn_}{grace}<Rhythm ref=\"{r}\"/>{nrefs}"
                ));
                if let Some(verses) = beat_lyrics.get(&(bar.id, voice_index, beat_index)) {
                    beats.push_str("<Lyrics>");
                    for verse in verses {
                        beats.push_str(&format!("<Line>{}</Line>", cdata(verse)));
                    }
                    beats.push_str("</Lyrics>");
                }
                beats.push_str("</Beat>");
                beat_ids.push(bid.to_string());
                bid += 1;
            }
            voices.push_str(&format!(
                "<Voice id=\"{vid}\"><Beats>{}</Beats></Voice>",
                beat_ids.join(" ")
            ));
            voice_ids.push(vid.to_string());
            vid += 1;
        }
        if voice_ids.is_empty() {
            // Guitar Pro fails on a bar with no voice; it writes a rest instead.
            let time = time_of_bar.get(&bar.id).copied().unwrap_or((4, 4));
            let mut beat_ids = Vec::new();
            for rest in bar_rest(time) {
                let r = index_of(rest);
                beats.push_str(&format!("<Beat id=\"{bid}\"><Rhythm ref=\"{r}\"/></Beat>"));
                beat_ids.push(bid.to_string());
                bid += 1;
            }
            voices.push_str(&format!(
                "<Voice id=\"{vid}\"><Beats>{}</Beats></Voice>",
                beat_ids.join(" ")
            ));
            voice_ids.push(vid.to_string());
            vid += 1;
        }
        while voice_ids.len() < 4 {
            voice_ids.push("-1".into());
        }
        let clef = bar
            .clef
            .as_deref()
            .map(|c| format!("<Clef>{}</Clef>", esc(c)))
            .unwrap_or_default();
        bars.push_str(&format!(
            "<Bar id=\"{}\">{clef}<Voices>{}</Voices></Bar>",
            bar.id,
            voice_ids.join(" ")
        ));
    }

    let rhythms: String = table
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let dot = if r.dots > 0 {
                format!("<AugmentationDot count=\"{}\"/>", r.dots)
            } else {
                String::new()
            };
            let tup = r
                .tuplet
                .map(|(n, d)| format!("<PrimaryTuplet num=\"{n}\" den=\"{d}\"/>"))
                .unwrap_or_default();
            format!(
                "<Rhythm id=\"{i}\"><NoteValue>{}</NoteValue>{dot}{tup}</Rhythm>",
                super::note_value::spell(r.value)
            )
        })
        .collect();

    let master: String = doc
        .master_bars
        .iter()
        .map(|m| {
            // <Section> must precede <Bars>: the element is sequenced, and Guitar
            // Pro drops a section that arrives after the bar list.
            let sec = m
                .section
                .as_deref()
                .map(|s| {
                    format!(
                        "<Section><Letter>{}</Letter><Text>{}</Text></Section>",
                        cdata(""),
                        cdata(s)
                    )
                })
                .unwrap_or_default();
            let db = if m.double_bar { "<DoubleBar/>" } else { "" };
            let repeat = if m.repeat_start || m.repeat_end.is_some() {
                let start = if m.repeat_start { " start=\"true\"" } else { "" };
                let end = if m.repeat_end.is_some() { " end=\"true\"" } else { "" };
                let count = m.repeat_end.map(|n| format!(" count=\"{n}\"")).unwrap_or_default();
                format!("<Repeat{start}{end}{count}/>")
            } else { String::new() };
            let alternative = if m.alternate_ending != 0 { format!("<Alternative mask=\"{}\"/>", m.alternate_ending) } else { String::new() };
            let direction = m.direction.as_deref().map(|d| format!("<Direction>{}</Direction>", cdata(d))).unwrap_or_default();
            let refs: Vec<String> = m.bar_ids.iter().map(|i| i.to_string()).collect();
            format!(
                "<MasterBar>{}<Time>{}/{}</Time>{sec}{db}{repeat}{alternative}{direction}<Bars>{}</Bars></MasterBar>",
                super::key::xml(doc.key),
                m.time.0,
                m.time.1,
                refs.join(" ")
            )
        })
        .collect();

    let master_track: String = if doc.tempo_map.is_empty() {
        String::new()
    } else {
        let track_ids: Vec<String> = doc.tracks.iter().map(|t| t.id.to_string()).collect();
        // The canonical tempo automation is the GP8 element form: kind,
        // interpolation flag, bar, position, visibility, and a `bpm unit`
        // value in quarter notes.
        let automations = super::tempo::automations_xml(&doc.tempo_map);
        format!(
            "<MasterTrack><Tracks>{}</Tracks><Automations>{automations}</Automations></MasterTrack>",
            track_ids.join(" ")
        )
    };

    let tracks: String = doc.tracks.iter().enumerate().map(|(index, t)| {
        let pitched_index = doc.tracks[..index].iter().filter(|o| !super::instrument::is_percussion(o)).count();
        let generator_metadata = t.generator_metadata.as_ref().and_then(|metadata| {
            serde_json::to_string(metadata).ok().map(|json| {
                format!("<Properties><Property name=\"GeneratorMetadata\"><Text>{}</Text></Property></Properties>", esc(&json))
            })
        }).unwrap_or_default();
        super::instrument::track_xml(
            t, pitched_index, &cdata(&t.name), &generator_metadata,
            &track_lyrics_xml(doc.lyric_lines(index)),
        )
    }).collect();

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<GPIF><GPVersion>8.1.5</GPVersion>\
<GPRevision required=\"12024\" recommended=\"13000\">13008</GPRevision>\
<Encoding><EncodingDescription>GP8</EncodingDescription></Encoding>\
<Score><Title>{}</Title><Artist>{}</Artist>\
<ScoreZoomPolicy>Value</ScoreZoomPolicy><ScoreZoom>1.5</ScoreZoom></Score>\
{master_track}<Tracks>{tracks}</Tracks><MasterBars>{master}</MasterBars>\
<Bars>{bars}</Bars><Voices>{voices}</Voices><Beats>{beats}</Beats>\
<Notes>{notes}</Notes><Rhythms>{rhythms}</Rhythms>\
<ScoreViews><ScoreView id=\"0\"/><ScoreView id=\"1\"/><ScoreView id=\"2\"/></ScoreViews></GPIF>",
        cdata(&doc.title),
        cdata(&doc.artist)
    )
}

fn replace_value(region: &str, property: &str, child: &str, value: &str) -> Option<String> {
    let marker = format!("<Property name=\"{property}\">");
    let start = region.find(&marker)? + marker.len();
    let open = format!("<{child}>");
    let close = format!("</{child}>");
    let child_start = region[start..].find(&open)? + start + open.len();
    let child_end = region[child_start..].find(&close)? + child_start;
    let mut out = region.to_string();
    out.replace_range(child_start..child_end, value);
    Some(out)
}

/// Patches model-owned scalar note fields into retained GPIF, preserving all
/// elements the model does not own. Structural edits fall back to regeneration.
pub(crate) fn patch_source(doc: &Document, source: &str) -> Option<String> {
    if source.contains("name=\"GeneratorMetadata\"")
        || doc
            .tracks
            .iter()
            .any(|track| track.generator_metadata.is_some())
    {
        return None;
    }
    // The capo lives outside the notes, so a changed capo needs regeneration.
    let source_capos = super::parse::parse(source)
        .ok()
        .map(|d| d.tracks.iter().map(|t| t.capo).collect::<Vec<_>>());
    if source_capos != Some(doc.tracks.iter().map(|t| t.capo.max(0)).collect()) {
        return None;
    }
    let ids = source
        .match_indices("<Note id=\"")
        .filter_map(|(start, _)| {
            let begin = start + 10;
            let end = source[begin..].find('\"')? + begin;
            source[begin..end].parse::<u32>().ok()
        })
        .collect::<Vec<_>>();
    let notes = doc
        .bars
        .iter()
        .flat_map(|bar| bar.voices.iter())
        .flat_map(|voice| voice.beats.iter())
        .flat_map(|beat| beat.notes.iter())
        .collect::<Vec<_>>();
    if ids.len() != notes.len() {
        return None;
    }
    let mut output = source.to_string();
    for (id, note) in ids.into_iter().zip(notes) {
        let marker = format!("<Note id=\"{id}\"");
        let start = output.find(&marker)?;
        let end = output[start..].find("</Note>")? + start + "</Note>".len();
        let mut region = output[start..end].to_string();
        if let Some(midi) = note.midi {
            if let Some(next) = replace_value(&region, "Midi", "Number", &midi.to_string()) {
                region = next;
            }
        }
        if let Some(fret) = note.fret {
            if let Some(next) = replace_value(&region, "Fret", "Fret", &fret.to_string()) {
                region = next;
            }
        }
        if let Some(string) = note.string {
            if let Some(next) = replace_value(&region, "String", "String", &string.to_string()) {
                region = next;
            }
        }
        output.replace_range(start..end, &region);
    }
    Some(output)
}

#[cfg(test)]
#[path = "write_test.rs"]
mod tests;
