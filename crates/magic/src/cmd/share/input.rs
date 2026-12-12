//! Interactive mode (`--control`): browser input events -> injection backends.
//!
//! Wire format (POST `/input?k=<key>`, `text/plain`), one event per line:
//! `m x y` move, `d b x y` / `u b x y` button down/up (browser button index),
//! `w dx dy` wheel (pixels), `kd <code> <key>` / `ku <code> <key>` key down/up
//! (`KeyboardEvent.code` / `.key`). `x`/`y` are normalized 0..1 over the shared image.

use anyhow::{Context, Result, bail};
pub use magic_sys::input::{Button, Event, keysym, keysym_name, notches, to_pixels, unit};

pub const MAX_BODY: usize = 64 << 10;

/// Parse a batch. Unknown keys/buttons are skipped; malformed lines are errors.
pub fn parse(body: &str) -> Result<Vec<Event>> {
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let (op, rest) = line.split_once(' ').unwrap_or((line, ""));
        let nums = |n: usize| -> Result<Vec<f64>> {
            let v: Vec<f64> = rest
                .split(' ')
                .map(str::parse)
                .collect::<Result<_, _>>()
                .with_context(|| format!("bad numbers in {line:?}"))?;
            if v.len() != n || v.iter().any(|x| !x.is_finite()) {
                bail!("bad event {line:?}");
            }
            Ok(v)
        };
        match op {
            "m" => {
                let v = nums(2)?;
                out.push(Event::Move {
                    x: unit(v[0]),
                    y: unit(v[1]),
                });
            }
            "d" | "u" => {
                let v = nums(3)?;
                if let Some(b) = (v[0] >= 0.0 && v[0] < 256.0)
                    .then(|| Button::from_browser(v[0] as u8))
                    .flatten()
                {
                    out.push(Event::Button {
                        b,
                        down: op == "d",
                        x: unit(v[1]),
                        y: unit(v[2]),
                    });
                }
            }
            "w" => {
                let v = nums(2)?;
                out.push(Event::Wheel {
                    dx: v[0].clamp(-10_000.0, 10_000.0),
                    dy: v[1].clamp(-10_000.0, 10_000.0),
                });
            }
            "kd" | "ku" => {
                let (code, key) = rest
                    .split_once(' ')
                    .with_context(|| format!("bad key event {line:?}"))?;
                if let Some(sym) = keysym(key, code) {
                    out.push(Event::Key {
                        sym,
                        down: op == "kd",
                    });
                }
            }
            _ => bail!("unknown event {line:?}"),
        }
    }
    Ok(out)
}

/// Something that turns events into real input.
pub trait Inject: Send {
    fn inject(&mut self, evs: &[Event]) -> Result<()>;
}

/// X11 via `xdotool` (one chained invocation per batch).
pub struct Xdo {
    region: (i32, i32, u32, u32),
    wheel: (f64, f64),
}

const WHEEL_STEP: f64 = 50.0;

impl Xdo {
    /// `region` = (w, h, x, y) of the capture, or the whole display.
    pub fn new(region: Option<(u32, u32, i32, i32)>) -> Result<Self> {
        let region = match region {
            Some((w, h, x, y)) => (x.max(0), y.max(0), w, h),
            None => {
                let out = std::process::Command::new("xdotool")
                    .arg("getdisplaygeometry")
                    .output()
                    .context("run xdotool (missing? run `magic doctor`)")?;
                if !out.status.success() {
                    bail!(
                        "xdotool failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
                let s = String::from_utf8_lossy(&out.stdout);
                let mut it = s.split_whitespace().map(str::parse::<u32>);
                match (it.next(), it.next()) {
                    (Some(Ok(w)), Some(Ok(h))) => (0, 0, w, h),
                    _ => bail!("xdotool getdisplaygeometry: unexpected {s:?}"),
                }
            }
        };
        Ok(Self {
            region,
            wheel: (0.0, 0.0),
        })
    }

    pub fn args(&mut self, evs: &[Event]) -> Vec<String> {
        let mut a: Vec<String> = Vec::new();
        let mv = |a: &mut Vec<String>, x, y| {
            let (px, py) = to_pixels(x, y, self.region);
            a.extend(["mousemove".into(), px.to_string(), py.to_string()]);
        };
        for e in evs {
            match *e {
                Event::Move { x, y } => mv(&mut a, x, y),
                Event::Button { b, down, x, y } => {
                    mv(&mut a, x, y);
                    a.push(if down { "mousedown" } else { "mouseup" }.into());
                    a.push(b.x11().to_string());
                }
                Event::Wheel { dx, dy } => {
                    let v = notches(&mut self.wheel.1, dy, WHEEL_STEP);
                    let h = notches(&mut self.wheel.0, dx, WHEEL_STEP);
                    for (n, neg, pos) in [(v, 4, 5), (h, 6, 7)] {
                        if n != 0 {
                            let btn: u8 = if n < 0 { neg } else { pos };
                            a.extend([
                                "click".into(),
                                "--repeat".into(),
                                n.unsigned_abs().min(20).to_string(),
                                btn.to_string(),
                            ]);
                        }
                    }
                }
                Event::Key { sym, down } => {
                    a.push(if down { "keydown" } else { "keyup" }.into());
                    a.push(keysym_name(sym));
                }
            }
        }
        a
    }
}

impl Inject for Xdo {
    fn inject(&mut self, evs: &[Event]) -> Result<()> {
        let a = self.args(evs);
        if a.is_empty() {
            return Ok(());
        }
        let st = std::process::Command::new("xdotool")
            .args(&a)
            .stdin(std::process::Stdio::null())
            .status()
            .context("run xdotool (missing? run `magic doctor`)")?;
        if !st.success() {
            bail!("xdotool exited {st}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_batch() {
        let e = parse(
            "m 0.5 0.25\nd 0 0.1 0.2\r\nu 2 2 -1\nw 0 -120\nkd ShiftLeft Shift\nku Space  \n\n",
        )
        .unwrap();
        assert_eq!(
            e,
            vec![
                Event::Move { x: 0.5, y: 0.25 },
                Event::Button {
                    b: Button::Left,
                    down: true,
                    x: 0.1,
                    y: 0.2
                },
                Event::Button {
                    b: Button::Right,
                    down: false,
                    x: 1.0,
                    y: 0.0
                },
                Event::Wheel {
                    dx: 0.0,
                    dy: -120.0
                },
                Event::Key {
                    sym: 0xffe1,
                    down: true
                },
                Event::Key {
                    sym: 0x20,
                    down: false
                },
            ]
        );
    }

    #[test]
    fn parse_skips_and_rejects() {
        assert_eq!(
            parse("d 9 0 0\nkd Foo Dead\nkd X Unidentified").unwrap(),
            vec![]
        );
        for bad in [
            "m 1", "m a b", "m 1 2 3", "z", "kd", "m NaN 0", "d -1 0", "w inf 0",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn xdotool_args() {
        let mut x = Xdo {
            region: (100, 50, 200, 100),
            wheel: (0.0, 0.0),
        };
        let evs = parse("m 0.5 0.5\nd 0 0 0\nu 0 0 0\nw 0 120\nw -60 0\nkd ControlLeft Control\nkd KeyC c\nku KeyC c\nku ControlLeft Control").unwrap();
        assert_eq!(
            x.args(&evs).join(" "),
            "mousemove 200 100 mousemove 100 50 mousedown 1 mousemove 100 50 mouseup 1 \
             click --repeat 2 5 click --repeat 1 6 \
             keydown Control_L keydown U0063 keyup U0063 keyup Control_L"
        );
        assert!(x.args(&[]).is_empty());
    }
}
