//! Pure audio handling: 16-bit mono PCM WAV, the sample checks of `add`, and trimming,
//! levelling and joining of the chunks of `say`.

use super::text::End;

const FULL_SCALE: f64 = 32768.0;
/// Frames below this level are silence.
const SILENCE_DB: f64 = -50.0;
const TARGET_DB: f64 = -20.0;
/// Peaks above this are squeezed into what is left below full scale.
const KNEE: f64 = 0.8 * 32767.0;

/// Identity up to the knee, then a smooth approach to full scale.
fn soft_limit(x: f64) -> f64 {
    let room = f64::from(i16::MAX) - KNEE;
    match x.abs() {
        a if a <= KNEE => x,
        a => (KNEE + room * ((a - KNEE) / room).tanh()).copysign(x),
    }
}

/// Samples in 20 ms.
fn frame(rate: u32) -> usize {
    (rate as usize / 50).max(1)
}

/// RMS in dBFS; minus infinity for digital silence or nothing.
fn db(samples: &[i16]) -> f64 {
    let sum: f64 = samples.iter().map(|&s| f64::from(s).powi(2)).sum();
    let mean = sum / samples.len().max(1) as f64;
    10.0 * (mean / FULL_SCALE.powi(2)).log10()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wav {
    pub samples: Vec<i16>,
    pub rate: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    TooShort,
    TooQuiet,
    Clipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    Short,
    Noisy,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub seconds: f64,
    /// Any entry rejects the sample (exit 4, unless `--force`).
    pub rejects: Vec<Reject>,
    pub warnings: Vec<Warning>,
    /// Over 60 s: the caller keeps the first 60 s.
    pub too_long: bool,
}

/// Read a 16-bit mono PCM WAV file; other chunks before `data` are skipped.
pub fn read(bytes: &[u8]) -> Result<Wav, String> {
    if bytes.get(..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("not a WAV file".into());
    }
    let mut rest = &bytes[12..];
    let mut rate = None;
    while let Some((header, body)) = rest.split_at_checked(8) {
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        if &header[..4] == b"data" {
            let rate = rate.ok_or("WAV data before its format")?;
            // ffmpeg writing to a pipe cannot seek back to fill in the size.
            let data = match size {
                u32::MAX => body,
                n => body.get(..n as usize).ok_or("truncated WAV file")?,
            };
            let samples = data
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            return Ok(Wav { samples, rate });
        }
        if &header[..4] == b"fmt " {
            let f = body.get(..16).ok_or("truncated WAV file")?;
            let word = |at: usize| u16::from_le_bytes([f[at], f[at + 1]]);
            let hz = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
            // 1 = integer PCM.
            if (word(0), word(2), word(14)) != (1, 1, 16) || hz == 0 {
                return Err("expected 16-bit mono PCM".into());
            }
            rate = Some(hz);
        }
        // Chunks are padded to an even size.
        let next = (size as usize).saturating_add(size as usize % 2);
        rest = body.get(next..).unwrap_or_default();
    }
    Err("WAV file without data".into())
}

pub fn write(samples: &[i16], rate: u32) -> Vec<u8> {
    // A WAV file holds at most 4 GB; the callers stay far below that.
    let len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend(b"RIFF");
    out.extend((36 + len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(len.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    out
}

/// The sample checks of `add`.
pub fn check(samples: &[i16], rate: u32) -> Report {
    let seconds = samples.len() as f64 / f64::from(rate);
    let full = samples
        .iter()
        .filter(|&&s| f64::from(s).abs() >= 0.99 * FULL_SCALE)
        .count();
    let mut rejects = Vec::new();
    if seconds < 10.0 {
        rejects.push(Reject::TooShort);
    }
    if db(samples) < -45.0 {
        rejects.push(Reject::TooQuiet);
    }
    if full * 1000 > samples.len() {
        rejects.push(Reject::Clipped);
    }
    let mut warnings = Vec::new();
    if (10.0..25.0).contains(&seconds) {
        warnings.push(Warning::Short);
    }
    let mut levels: Vec<f64> = samples.chunks_exact(frame(rate)).map(db).collect();
    levels.sort_by(f64::total_cmp);
    if let Some(last) = levels.len().checked_sub(1) {
        let percentile = |p: f64| levels[(last as f64 * p).round() as usize];
        if percentile(0.9) - percentile(0.1) < 25.0 {
            warnings.push(Warning::Noisy);
        }
    }
    Report {
        seconds,
        rejects,
        warnings,
        too_long: seconds > 60.0,
    }
}

/// Cut the silence (below -50 dBFS) at both ends down to 50 ms; all silence = empty.
pub fn trim(samples: &[i16], rate: u32) -> &[i16] {
    let size = frame(rate);
    let loud = |f: &[i16]| db(f) >= SILENCE_DB;
    let Some(first) = samples.chunks(size).position(loud) else {
        return &[];
    };
    let last = samples.chunks(size).rposition(loud).unwrap_or(first);
    // 50 ms.
    let pad = rate as usize / 20;
    let start = (first * size).saturating_sub(pad);
    let end = ((last + 1) * size + pad).min(samples.len());
    &samples[start..end]
}

/// The gain that brings the voiced frames to -20 dBFS RMS; 1 when nothing is voiced.
pub fn level(samples: &[i16], rate: u32) -> f64 {
    let (mut sum, mut count) = (0.0, 0);
    for f in samples.chunks(frame(rate)).filter(|f| db(f) >= SILENCE_DB) {
        sum += f.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
        count += f.len();
    }
    if count == 0 {
        return 1.0;
    }
    let rms = (sum / count as f64).sqrt();
    FULL_SCALE * 10f64.powf(TARGET_DB / 20.0) / rms
}

/// A chunk ready to be joined: levelled, its peaks soft-limited, then trimmed. Level first: takes
/// differ by up to 17 LU, and on a quiet one the fixed threshold would cut the soft end of a word.
pub fn prepare(samples: &[i16], rate: u32) -> Vec<i16> {
    let gain = level(samples, rate);
    let levelled: Vec<i16> = samples
        .iter()
        .map(|&s| soft_limit(f64::from(s) * gain).round() as i16)
        .collect();
    trim(&levelled, rate).to_vec()
}

/// Concatenate the chunks with a pause (in seconds) between them, chosen by how the earlier one
/// ends. An empty chunk adds no samples and only ever lengthens the pause.
pub fn join(parts: &[(&[i16], End)], rate: u32, pause: f64, paragraph_pause: f64) -> Vec<i16> {
    let mut out = Vec::new();
    let mut silence = 0;
    for &(samples, end) in parts {
        let seconds = match end {
            End::Sentence => pause,
            End::Paragraph => paragraph_pause,
        };
        let after = (seconds * f64::from(rate)).round() as usize;
        if !samples.is_empty() {
            out.resize(out.len() + silence, 0);
            out.extend_from_slice(samples);
            silence = after;
        } else if !out.is_empty() {
            // The longer pause wins, so a silent paragraph end keeps its pause.
            silence = silence.max(after);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 8000;

    /// A square wave at `db` dBFS: its RMS and peak are both `db`.
    fn tone(db: f64, seconds: f64) -> Vec<i16> {
        let a = (32768.0 * 10f64.powf(db / 20.0)).round() as i16;
        (0..(seconds * f64::from(RATE)) as usize)
            .map(|i| if i % 2 == 0 { a } else { -a })
            .collect()
    }

    /// Alternating seconds of speech-like level and of `floor`.
    fn speech(floor: &[i16], seconds: usize) -> Vec<i16> {
        let loud = tone(-15.0, 1.0);
        (0..seconds)
            .flat_map(|i| if i % 2 == 0 { &loud[..] } else { floor })
            .copied()
            .collect()
    }

    fn rms_db(s: &[i16]) -> f64 {
        let sum: f64 = s.iter().map(|&x| f64::from(x).powi(2)).sum();
        10.0 * (sum / s.len() as f64 / 32768f64.powi(2)).log10()
    }

    /// A WAV file from raw chunks, with the declared size of `data` overridden.
    fn riff(format: u16, channels: u16, bits: u16, data: &[u8], size: Option<u32>) -> Vec<u8> {
        let align = channels * bits / 8;
        let mut b = b"RIFF\xff\xff\xff\xffWAVEfmt ".to_vec();
        b.extend(16u32.to_le_bytes());
        b.extend(format.to_le_bytes());
        b.extend(channels.to_le_bytes());
        b.extend(RATE.to_le_bytes());
        b.extend((RATE * u32::from(align)).to_le_bytes());
        b.extend(align.to_le_bytes());
        b.extend(bits.to_le_bytes());
        // An extra chunk of odd size, padded to even.
        b.extend(b"LIST\x03\x00\x00\x00abc\x00data");
        b.extend(size.unwrap_or(data.len() as u32).to_le_bytes());
        b.extend(data);
        b
    }

    #[test]
    fn wav_round_trip() {
        let samples = vec![0, 1, -1, i16::MAX, i16::MIN];
        let bytes = write(&samples, 44_100);
        assert_eq!(bytes.len(), 44 + 10);
        let wav = read(&bytes).unwrap();
        assert_eq!((wav.rate, wav.samples), (44_100, samples));
        // Extra chunks before `data`, and ffmpeg's piped size.
        for size in [None, Some(u32::MAX)] {
            let wav = read(&riff(1, 1, 16, &[1, 0, 2, 0], size)).unwrap();
            assert_eq!((wav.rate, wav.samples), (RATE, vec![1, 2]));
        }
    }

    #[test]
    fn rejects_non_pcm16() {
        for (format, channels, bits) in [(3, 1, 16), (1, 2, 16), (1, 1, 8), (1, 1, 24)] {
            let bytes = riff(format, channels, bits, &[0; 12], None);
            assert!(read(&bytes).is_err(), "{format} {channels} {bits}");
        }
        assert!(read(b"").is_err());
        assert!(read(b"RIFF\x04\x00\x00\x00WAVE").is_err());
        assert!(read(b"not a wav file at all").is_err());
        // Cut off in the middle of the data.
        assert!(read(&riff(1, 1, 16, &[0; 4], Some(100))).is_err());
        assert!(read(&riff(1, 1, 16, &[0; 4], None)[..30]).is_err());
    }

    #[test]
    fn check_clipped() {
        let mut s = speech(&tone(-60.0, 1.0), 30);
        let n = s.len() / 1000;
        s[..n].fill(i16::MIN);
        assert_eq!(check(&s, RATE).rejects, []);
        // 0.99 of full scale counts, just below does not.
        s[n] = 32_440;
        assert_eq!(check(&s, RATE).rejects, []);
        s[n] = 32_441;
        assert_eq!(check(&s, RATE).rejects, [Reject::Clipped]);
    }

    #[test]
    fn check_short_and_silent() {
        let floor = tone(-60.0, 1.0);
        let r = check(&speech(&floor, 9), RATE);
        assert_eq!((r.seconds, r.rejects), (9.0, vec![Reject::TooShort]));
        let r = check(&speech(&floor, 10), RATE);
        assert_eq!((r.rejects, r.warnings), (vec![], vec![Warning::Short]));
        let r = check(&speech(&floor, 25), RATE);
        assert_eq!((r.warnings, r.too_long), (vec![], false));
        assert!(!check(&speech(&floor, 60), RATE).too_long);
        assert!(check(&speech(&floor, 61), RATE).too_long);
        for quiet in [tone(-46.0, 30.0), vec![0; 30 * RATE as usize]] {
            assert_eq!(check(&quiet, RATE).rejects, [Reject::TooQuiet]);
        }
        assert_eq!(check(&tone(-44.0, 30.0), RATE).rejects, []);
        let r = check(&[], RATE);
        assert_eq!(r.rejects, [Reject::TooShort, Reject::TooQuiet]);
    }

    #[test]
    fn check_noise_warns() {
        let r = check(&speech(&tone(-35.0, 1.0), 30), RATE);
        assert_eq!((r.rejects, r.warnings), (vec![], vec![Warning::Noisy]));
        let r = check(&speech(&tone(-45.0, 1.0), 30), RATE);
        assert_eq!(r.warnings, []);
    }

    #[test]
    fn levels_two_chunks_to_same_rms() {
        let pad = vec![0; RATE as usize];
        for db in [-34.0, -9.0] {
            let chunk = [&pad[..], &tone(db, 1.0), &pad].concat();
            let out = prepare(&chunk, RATE);
            // 50 ms of silence stay at both ends.
            let edge = RATE as usize / 20;
            assert_eq!(out.len(), RATE as usize + 2 * edge, "{db}");
            assert!(
                out[..edge]
                    .iter()
                    .chain(&out[out.len() - edge..])
                    .all(|&x| x == 0)
            );
            let voiced = rms_db(&out[edge..out.len() - edge]);
            assert!((voiced + 20.0).abs() < 0.1, "{db}: {voiced}");
        }
        // One full-scale click does not hold a quiet chunk down; the click is limited.
        for click in [i16::MAX, i16::MIN] {
            let mut peaky = tone(-34.0, 3.0);
            peaky[100] = click;
            let out = prepare(&peaky, RATE);
            let rest = rms_db(&out[200..]);
            assert!((rest + 20.0).abs() < 0.5, "{rest}");
            assert!(out[100].unsigned_abs() > 30_000);
            assert_eq!(out[100].signum(), click.signum());
        }
        // Short silence at the ends is kept as it is.
        let tight = tone(-20.0, 1.0);
        assert_eq!(trim(&tight, RATE), tight);
    }

    #[test]
    fn silence_is_not_amplified() {
        for s in [vec![0; 8000], tone(-55.0, 1.0), Vec::new()] {
            assert_eq!(level(&s, RATE), 1.0);
            assert!(trim(&s, RATE).is_empty());
            assert!(prepare(&s, RATE).is_empty());
        }
        // Quiet parts do not count towards the level of the voiced ones.
        let s = [tone(-20.0, 1.0), tone(-55.0, 3.0)].concat();
        assert!((level(&s, RATE) - 1.0).abs() < 0.001);
    }

    #[test]
    fn quiet_take_keeps_its_soft_ending() {
        // 20 dB below the voice, but under -50 dBFS as recorded.
        let s = [tone(-38.0, 1.0), tone(-55.0, 0.5)].concat();
        assert!(prepare(&s, RATE).len() >= s.len() - frame(RATE));
    }

    #[test]
    fn join_inserts_pauses() {
        let (a, b, c) = ([1i16; 3], [2i16; 2], [3i16; 1]);
        let parts = [
            (&a[..], End::Sentence),
            (&b[..], End::Paragraph),
            (&c[..], End::Paragraph),
        ];
        let got = join(&parts, 10, 0.2, 0.5);
        assert_eq!(got, [1, 1, 1, 0, 0, 2, 2, 0, 0, 0, 0, 0, 3]);
        // An empty (all silent) chunk adds neither samples nor a second pause.
        let parts = [
            (&a[..], End::Sentence),
            (&[][..], End::Sentence),
            (&c[..], End::Sentence),
        ];
        assert_eq!(join(&parts, 10, 0.2, 0.5), [1, 1, 1, 0, 0, 3]);
        assert!(join(&[], 10, 0.2, 0.5).is_empty());
        // A silent chunk ending a paragraph keeps the paragraph pause; none at either end.
        let parts = [
            (&[][..], End::Paragraph),
            (&a[..], End::Sentence),
            (&[][..], End::Paragraph),
            (&c[..], End::Sentence),
            (&[][..], End::Paragraph),
        ];
        assert_eq!(join(&parts, 10, 0.2, 0.5), [1, 1, 1, 0, 0, 0, 0, 0, 3]);
    }
}
