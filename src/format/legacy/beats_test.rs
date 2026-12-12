use super::super::fixture::{quarter, write, Beat, Format, Note, Song};
use super::super::read_with_report;
use super::*;

#[test]
fn dynamics_are_named_from_ppp_to_fff() {
    let names: Vec<_> = (1..=8).map(|i| dynamic_name(i).unwrap()).collect();
    assert_eq!(names, ["PPP", "PP", "P", "MP", "MF", "F", "FF", "FFF"]);
    assert_eq!(dynamic_name(0), None);
    assert_eq!(dynamic_name(9), None);
}

#[test]
fn a_dynamic_applies_until_the_next_one() {
    let loud = Beat {
        notes: vec![Note {
            string: 1,
            dynamic: Some(7),
            ..Note::default()
        }],
        ..Beat::default()
    };
    let song = Song::guitar(vec![vec![quarter(1, 0), loud, quarter(1, 2)]]);
    for format in [Format::Gp3, Format::Gp4, Format::Gp5v10] {
        let (doc, _) = read_with_report(&write(&song, format)).unwrap();
        let dynamics: Vec<_> = doc.bars[0].voices[0]
            .beats
            .iter()
            .map(|b| b.dynamic.clone().unwrap())
            .collect();
        assert_eq!(
            dynamics,
            ["F", "FF", "FF"],
            "{format:?}: forte until marked, then sticky"
        );
    }
}

#[test]
fn a_bend_curve_reduces_to_three_points() {
    let rise = bend_technique(&[(0, 0), (6, 100), (12, 100)]);
    assert_eq!(
        rise,
        Technique::Bend {
            origin: 0,
            middle: 100,
            dest: 100
        }
    );
    let release = bend_technique(&[(0, 100), (6, 50), (12, 0)]);
    assert_eq!(
        release,
        Technique::Bend {
            origin: 100,
            middle: 50,
            dest: 0
        }
    );
    let two = bend_technique(&[(0, 0), (12, 50)]);
    assert_eq!(
        two,
        Technique::Bend {
            origin: 0,
            middle: 50,
            dest: 50
        }
    );
    assert_eq!(
        bend_technique(&[]),
        Technique::Bend {
            origin: 0,
            middle: 0,
            dest: 0
        }
    );
}

#[test]
fn a_capo_raises_the_sounding_pitch_but_not_the_tuning() {
    let mut song = Song::guitar(vec![vec![quarter(6, 0)]]);
    song.tracks[0].capo = 2;
    let (doc, _) = read_with_report(&write(&song, Format::Gp5v10)).unwrap();
    assert_eq!(doc.tracks[0].tuning[0], 40);
    assert_eq!(doc.bars[0].voices[0].beats[0].notes[0].midi, Some(42));
}

#[test]
fn a_capo_is_kept_on_the_model_track() {
    // The pitch already counts the capo; the track must say so too, or a writer would lose it.
    let mut song = Song::guitar(vec![vec![quarter(6, 0)]]);
    song.tracks[0].capo = 2;
    for format in [Format::Gp5v10, Format::Gp4] {
        let (doc, _) = read_with_report(&write(&song, format)).unwrap();
        assert_eq!(doc.tracks[0].capo, 2, "{format:?}");
    }
}
