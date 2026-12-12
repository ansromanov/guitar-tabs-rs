use super::*;
use crate::model::Technique;

#[test]
fn a_grace_beat_takes_no_time_from_the_bar() {
    let plain = crate::fixtures::power_chords();
    let before = beat_positions(&plain, 0, 0, 0);
    for on_beat in [false, true] {
        let mut doc = plain.clone();
        let beats = &mut doc.bars[0].voices[0].beats;
        let mut grace = beats[1].clone();
        for note in &mut grace.notes {
            note.techniques.push(Technique::Grace { on_beat });
        }
        beats.insert(1, grace);
        let after = beat_positions(&doc, 0, 0, 0);
        assert_eq!(after.len(), before.len() + 1);
        // the beats after the grace keep their onsets
        assert_eq!(after[2].onset, before[1].onset);
        assert_eq!(after[3].onset, before[2].onset);
        // the grace sits a thirty-second before its main beat, and lasts that long
        let thirty_second = Fraction::new(1, 32);
        assert_eq!(after[1].duration, thirty_second);
        assert_eq!(after[1].onset.plus(thirty_second), before[1].onset);
    }
}
