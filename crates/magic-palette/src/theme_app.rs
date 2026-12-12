//! `App` side of theming and scripting (child module of `app.rs`, so it sees `App`'s fields while
//! `app.rs` keeps a few hook lines): `reload` (theme from `palette.toml`, documents rebuilt only
//! when the theme changed), `key` (one shell key from a script), `shot` (panel → PNG).
//! Owner: L2 theming / mock.

use std::path::Path;

use super::App;
use crate::shell::{Flow, Handler, Shell, ShellEvent};
use crate::ui::doc::PaletteDoc;
use crate::ui::theme::{PANEL_H, PANEL_W};

impl App {
    /// `reload`: re-read `palette.toml`'s theme; rebuild the palette document when it changed
    /// (the built-in editor document is rebuilt when its next window opens).
    pub(super) fn reload_theme(&mut self, shell: &mut dyn Shell) {
        let Some(s) = crate::theme_live::read_settings(&self.paths.settings_file()) else {
            return;
        };
        self.settings.theme = s.theme;
        let theme = crate::theme_live::resolve(self.settings.theme.as_ref());
        if theme == self.theme {
            return;
        }
        match PaletteDoc::new(&theme, 1.0) {
            Ok(doc) => {
                self.doc = doc;
                self.theme = theme;
                if self.builtin.is_none() {
                    self.edit_doc = None;
                }
                self.render(shell, true);
                if self.debug {
                    eprintln!("magic-palette: theme {}", self.theme.name);
                }
            }
            Err(e) => eprintln!("magic-palette: theme: {e:#}"),
        }
    }

    /// `key <k>`: as if the shell delivered it. `text:<s>` and a plain character are typed
    /// text (the shells deliver printable input as text, not as keys).
    pub(super) fn script_key(&mut self, shell: &mut dyn Shell, k: &str) -> Flow {
        if let Some(t) = k.strip_prefix("text:") {
            return self.event(shell, ShellEvent::Text(t.to_string()));
        }
        match k.parse::<palette_core::model::PaletteKey>() {
            Ok(p)
                if p.mods == Default::default()
                    && matches!(p.key, palette_core::model::Key::Char(_)) =>
            {
                self.event(shell, ShellEvent::Text(k.to_string()))
            }
            Ok(k) => self.event(shell, ShellEvent::Key(k)),
            Err(_) => {
                eprintln!("magic-palette: key {k:?}: unknown key");
                Flow::Continue
            }
        }
    }

    /// `shot <path>`: the panel as a PNG (CSS px, scale 1), whether or not it is shown.
    pub(super) fn shot(&mut self, path: &str) {
        let m = self.engine.model();
        self.doc.apply(&m);
        self.model = m;
        let mut p = crate::shell::buffers::Painter::default();
        let rgba = p.paint(self.doc.document(), PANEL_W, PANEL_H, 1.0);
        if let Err(e) = write_png(Path::new(path), PANEL_W, PANEL_H, rgba) {
            eprintln!("magic-palette: shot {path}: {e}");
        }
    }
}

/// Premultiplied RGBA → straight-alpha PNG.
pub fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let mut px = rgba.to_vec();
    for c in px.as_chunks_mut::<4>().0 {
        let a = u16::from(c[3]);
        if a != 0 && a != 255 {
            for v in &mut c[..3] {
                *v = ((u16::from(*v) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(&px).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::{AppConfig, Queue, RecordFx};
    use super::*;
    use crate::shell::NullShell;
    use palette_core::paths::{Env, Paths};
    use palette_core::settings::Settings;
    use palette_core::sock::Cmd;

    fn paths(tmp: &tempfile::TempDir) -> Paths {
        let p = |s: &str| Some(tmp.path().join(s).to_string_lossy().into_owned());
        Paths::from(&Env {
            home: p("home"),
            config: p("config"),
            data: p("data"),
            state: p("state"),
            cache: p("cache"),
            runtime: p("run"),
            uid: 0,
        })
    }

    fn run(a: &mut App, sh: &mut NullShell, c: Cmd) {
        a.enqueue(c);
        a.event(sh, ShellEvent::Wake);
    }

    #[test]
    fn reload_switches_theme_key_and_shot() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(&tmp);
        let toml = p.settings_file();
        std::fs::create_dir_all(toml.parent().unwrap()).unwrap();
        std::fs::write(&toml, "theme = \"midnight\"\n").unwrap();
        let settings = crate::theme_live::read_settings(&toml).unwrap();
        let cfg = AppConfig {
            paths: p.clone(),
            settings,
            fx: Box::new(RecordFx::default()),
            plugins: false,
            exe: None,
            debug: false,
        };
        let mut sh = NullShell::default();
        let mut a = App::new(cfg, sh.waker(), Queue::default()).unwrap();
        assert_eq!(a.theme.name, "midnight");
        run(&mut a, &mut sh, Cmd::Show);

        // Same file: nothing rebuilt (the document stays the same object state).
        run(&mut a, &mut sh, Cmd::Reload);
        assert_eq!(a.theme.name, "midnight");

        std::fs::write(
            &toml,
            "[theme]\nname = \"pastel\"\n[theme.overrides]\naccent = \"#ff0000\"\n",
        )
        .unwrap();
        run(&mut a, &mut sh, Cmd::Reload);
        assert_eq!(a.theme.name, "pastel");
        assert_eq!(a.theme.color("accent"), Some([255, 0, 0, 255]));
        // A broken file keeps the running theme.
        std::fs::write(&toml, "theme = [").unwrap();
        run(&mut a, &mut sh, Cmd::Reload);
        assert_eq!(a.theme.name, "pastel");

        // Keys drive the engine; the document follows.
        for k in [">", "k", "text:2*3", "x", "backspace"] {
            run(&mut a, &mut sh, Cmd::Key(k.into()));
        }
        let s = a.snapshot();
        assert_eq!(
            (s.prefix.as_str(), s.input_before.as_str()),
            ("k", "2*3"),
            "{s:?}"
        );
        run(&mut a, &mut sh, Cmd::Key("no-such-key".into()));

        let png = tmp.path().join("shot.png");
        run(&mut a, &mut sh, Cmd::Shot(png.display().to_string()));
        let bytes = std::fs::read(&png).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        let dec = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (PANEL_W, PANEL_H));
        // Middle of the bar area = the theme background.
        let i = ((PANEL_H as usize / 2) * PANEL_W as usize + PANEL_W as usize - 30) * 4;
        let bg = a.theme.color("bg").unwrap();
        assert_eq!(&buf[i..i + 3], &bg[..3]);
        let _ = Settings::new();
    }
}
