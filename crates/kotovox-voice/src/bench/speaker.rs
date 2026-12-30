//! Local WAVs in recording order for one speaker. Test code only.
use super::{audio, manifest};
use std::collections::HashSet;
use std::path::PathBuf;

pub(crate) struct Clip<'a> {
    pub index: usize,
    pub total: usize,
    pub audio: &'a [f32],
    pub reference: &'a str,
}

pub(crate) fn visit(consume: impl FnMut(Clip) -> Result<(), String>) -> Result<usize, String> {
    let file = PathBuf::from(std::env::var_os("KOTOVOX_SPEAKER_TSV").ok_or("set KOTOVOX_SPEAKER_TSV")?);
    let folder = file.parent().ok_or("expected a manifest file")?;
    let source = std::fs::read_to_string(&file).map_err(|_| "unreadable manifest")?;
    replay(&source, |file| audio::read_wav(&folder.join(file)), consume)
}

fn replay(
    source: &str,
    mut read: impl FnMut(&str) -> Result<Vec<f32>, String>,
    mut consume: impl FnMut(Clip) -> Result<(), String>,
) -> Result<usize, String> {
    let rows = manifest::load(source, None, false, |_| unreachable!())?;
    let total = rows.len();
    let mut seen = HashSet::new();
    for (index, row) in rows.into_iter().enumerate() {
        if row.text.is_empty() || row.target.is_some() {
            return Err(format!("line {}: expected WAV and reference only", row.line));
        }
        let audio = read(row.file).map_err(|_| format!("line {}: unreadable WAV", row.line))?;
        if audio.is_empty() || !seen.insert(manifest::fingerprint(&audio)) {
            return Err(format!("line {}: empty or repeated audio", row.line));
        }
        consume(Clip { index, total, audio: &audio, reference: row.text })?;
    }
    Ok(total)
}

#[test]
fn one_audio_clip_per_row_and_no_duplicated_recording() {
    let two = "# speaker\nfirst.wav\t青山\nsecond.wav\t青山";
    let mut indices = Vec::new();
    replay(
        two,
        |p| Ok(vec![p.as_bytes()[0] as f32 / 256.]),
        |clip| {
            indices.push((clip.index, clip.total));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(indices, [(0, 2), (1, 2)]);
    let check = |input| replay(input, |_| Ok(vec![0.5]), |_| Ok(()));
    assert!(check(two).is_err());
    assert!(check("clip.wav\t").is_err());
    assert!(check("clip.wav\tMorning\tMorning").is_err());
    let error = replay(two, |p| Err(p.to_owned()), |_| Ok(())).unwrap_err();
    assert_eq!(error, "line 2: unreadable WAV");
}
