use super::*;

#[test]
fn write_reconciles_part_configuration_after_removing_tracks() {
    let mut doc = crate::fixtures::all_note_values();
    let track = doc.tracks[0].clone();
    for _ in 1..5 {
        crate::edits::create_track(&mut doc, track.clone());
    }

    let mut config = 6i32.to_be_bytes().to_vec();
    config.push(0);
    config.extend_from_slice(&5i32.to_be_bytes());
    config.extend_from_slice(&[1, 2, 3, 4, 5]);
    for value in 1..=5 {
        config.push(0);
        config.extend_from_slice(&1i32.to_be_bytes());
        config.push(value);
    }
    config.extend_from_slice(&[0xaa, 0xbb]);
    let entries = vec![
        ("Content/PartConfiguration".to_string(), config),
        ("Content/LayoutConfiguration".to_string(), vec![0x42]),
    ];
    let payload = write::write(&doc);
    let container = container::write_payload_with_entries(&payload, &entries).unwrap();
    doc.source = Some(SourceState {
        container,
        baseline: payload.clone(),
        payload,
        entries,
        lyrics: Default::default(),
    });

    crate::edits::remove_track(&mut doc, 4).unwrap();
    crate::edits::remove_track(&mut doc, 3).unwrap();
    let bytes = Gp::write(&doc).unwrap();
    let written = container::read_entries(&bytes).unwrap();
    let score = &written
        .iter()
        .find(|(name, _)| name == "Content/score.gpif")
        .unwrap()
        .1;
    let score = String::from_utf8(score.clone()).unwrap();
    assert_eq!(score.matches("<Track id=").count(), 3);
    let part = &written
        .iter()
        .find(|(name, _)| name == "Content/PartConfiguration")
        .unwrap()
        .1;

    assert_eq!(i32::from_be_bytes(part[..4].try_into().unwrap()), 4);
    assert_eq!(i32::from_be_bytes(part[5..9].try_into().unwrap()), 3);
    assert_eq!(&part[9..12], &[1, 2, 3]);
    assert_eq!(
        part[12..],
        [0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 1, 3, 0xaa, 0xbb]
    );
    assert_eq!(
        written
            .iter()
            .find(|(name, _)| name == "Content/LayoutConfiguration")
            .unwrap()
            .1,
        [0x42]
    );
}

#[test]
fn a_lyric_edit_on_an_imported_score_rewrites_the_container() {
    use crate::model::LyricLine;
    let original = Gp::write(&crate::fixtures::power_chords()).unwrap();
    let imported = Gp::read(&original).unwrap();
    let lines = vec![
        LyricLine {
            start_bar: 0,
            text: String::new(),
        },
        LyricLine {
            start_bar: 1,
            text: "  riv-er & sky\r\n© ]]> ".into(),
        },
    ];
    let edited = imported.with_lyric_lines(0, lines.clone()).unwrap();
    let saved = Gp::write(&edited).unwrap();
    let restored = Gp::read(&saved).unwrap();
    assert_eq!(restored.lyric_lines(0), lines);
    assert_eq!(restored.lyrics_by_beat(0), edited.lyrics_by_beat(0));
    assert_eq!(Gp::write(&restored).unwrap(), saved);
    let cleared = restored.with_lyric_lines(0, Vec::new()).unwrap();
    let restored = Gp::read(&Gp::write(&cleared).unwrap()).unwrap();
    assert!(restored.lyric_lines(0).is_empty());
    assert!(restored.lyrics_by_beat(0).is_empty());
}

#[test]
fn a_capo_set_after_reading_is_saved_even_when_notes_are_patched_in_place() {
    let bytes = Gp::write(&crate::fixtures::power_chords()).unwrap();
    let mut doc = Gp::read(&bytes).unwrap();
    doc.tracks[0].capo = 4;
    let saved = Gp::read(&Gp::write(&doc).unwrap()).unwrap();
    assert_eq!(saved.tracks[0].capo, 4);
}
