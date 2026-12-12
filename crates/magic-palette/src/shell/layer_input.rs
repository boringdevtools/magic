//! Layer shell input: seat, keyboard (+ repeat), pointer, `zwp_text_input_v3`, clipboard paste.
//!
//! Everything becomes [`ShellEvent`]s queued on [`State::pending`]:
//! - keys through [`keymap::map`]; Ctrl+V / Shift+Insert read the `wl_data_device` selection
//!   (`text/plain;charset=utf-8`, then `UTF8_STRING`, `text/plain`) and deliver it as `Text`;
//! - pointer coordinates are relative to the **panel** (the palette document), not the full
//!   surface; a press outside the panel is `Outside` (kaihuman: backdrop mousedown = close);
//! - IME: `preedit_string` / `commit_string` applied on `done` → `Preedit` / `Text`.
//!
//! Owner: T1.5 (docs/plans/palette-3-plan.md).

use std::io::Read;

use palette_core::model::Mods;
use smithay_client_toolkit::{
    data_device_manager::{
        DataDeviceManagerState, WritePipe,
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::DataSourceHandler,
    },
    dispatch2::Dispatch2,
    reexports::{
        calloop::PostAction,
        client::{
            Connection, QueueHandle,
            globals::GlobalList,
            protocol::{
                wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
                wl_data_source::WlDataSource, wl_keyboard::WlKeyboard, wl_pointer::WlPointer,
                wl_seat::WlSeat, wl_surface::WlSurface,
            },
        },
    },
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::WaylandSurface,
};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    zwp_text_input_v3::{self, ContentHint, ContentPurpose, ZwpTextInputV3},
};

use super::ShellEvent;
use super::keymap::{self, Mapped};
use super::layer::{State, Ud};

/// Linux `BTN_LEFT`.
const BTN_LEFT: u32 = 0x110;
/// Paste reads at most this much (the palette input is one line).
const PASTE_MAX: usize = 1 << 20;

#[derive(Default)]
struct Ime {
    preedit: Option<(String, i32, i32)>,
    commit: Option<String>,
    /// The surface has text-input focus (enter received).
    active: bool,
}

pub struct Input {
    pub(super) qh: QueueHandle<State>,
    pub(super) seat: SeatState,
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    mods: Mods,
    ti_manager: Option<ZwpTextInputManagerV3>,
    text_input: Option<ZwpTextInputV3>,
    ime: Ime,
    dd_manager: Option<DataDeviceManagerState>,
    data_device: Option<DataDevice>,
    /// Button 1 went down inside the panel (release goes to the panel too).
    pressed_inside: bool,
}

impl Input {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<State>) -> Self {
        Input {
            qh: qh.clone(),
            seat: SeatState::new(globals, qh),
            keyboard: None,
            pointer: None,
            mods: Mods::default(),
            ti_manager: globals.bind(qh, 1..=1, Ud).ok(),
            text_input: None,
            ime: Ime::default(),
            dd_manager: DataDeviceManagerState::bind(globals, qh).ok(),
            data_device: None,
            pressed_inside: false,
        }
    }

    /// The palette surface is being destroyed.
    pub(super) fn surface_gone(&mut self, _surface: &WlSurface) {
        self.pressed_inside = false;
        self.ime = Ime::default();
        if let Some(ti) = &self.text_input {
            ti.disable();
            ti.commit();
        }
    }
}

impl State {
    fn ours(&self, surface: &WlSurface) -> bool {
        self.surf
            .as_ref()
            .is_some_and(|s| s.layer.wl_surface() == surface)
    }

    fn key(&mut self, ev: &KeyEvent) {
        match keymap::map(ev.keysym, self.input.mods, ev.utf8.as_deref()) {
            Some(Mapped::Key(k)) => self.pending.push(ShellEvent::Key(k)),
            Some(Mapped::Text(t)) => self.pending.push(ShellEvent::Text(t)),
            Some(Mapped::Paste) => self.paste(),
            None => {}
        }
    }

    /// Read the clipboard selection asynchronously; the text arrives as `ShellEvent::Text`.
    fn paste(&mut self) {
        let Some(offer) = self
            .input
            .data_device
            .as_ref()
            .and_then(|d| d.data().selection_offer())
        else {
            return;
        };
        let mime = offer.with_mime_types(|m| {
            ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
                .into_iter()
                .find(|want| m.iter().any(|x| x == want))
                .map(str::to_string)
        });
        let Some(mime) = mime else { return };
        let Ok(pipe) = offer.receive(mime) else {
            return;
        };
        let mut buf = Vec::new();
        let res = self
            .handle
            .insert_source(pipe, move |_, f, st: &mut State| {
                // Level-triggered: one read per readiness never blocks; `&File` is `Read`.
                let mut chunk = [0u8; 8192];
                let mut file: &std::fs::File = f;
                match file.read(&mut chunk) {
                    Ok(0) => {
                        let text = String::from_utf8_lossy(&buf).into_owned();
                        if !text.is_empty() {
                            st.pending.push(ShellEvent::Text(text));
                        }
                        PostAction::Remove
                    }
                    Ok(n) if buf.len() + n <= PASTE_MAX => {
                        buf.extend_from_slice(&chunk[..n]);
                        PostAction::Continue
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => PostAction::Continue,
                    Ok(_) | Err(_) => PostAction::Remove,
                }
            });
        if let Err(e) = res {
            eprintln!("magic-palette: paste: {e}");
        }
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.input.seat
    }

    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: WlSeat) {
        self.seat_extras(qh, &seat);
    }

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard && self.input.keyboard.is_none() {
            let cb = Box::new(|st: &mut State, _: &WlKeyboard, ev: KeyEvent| st.key(&ev));
            match self
                .input
                .seat
                .get_keyboard_with_repeat(qh, &seat, None, self.handle.clone(), cb)
            {
                Ok(k) => self.input.keyboard = Some(k),
                Err(e) => eprintln!("magic-palette: keyboard: {e}"),
            }
        }
        if cap == Capability::Pointer && self.input.pointer.is_none() {
            match self.input.seat.get_pointer(qh, &seat) {
                Ok(p) => self.input.pointer = Some(p),
                Err(e) => eprintln!("magic-palette: pointer: {e}"),
            }
        }
        self.seat_extras(qh, &seat);
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard
            && let Some(k) = self.input.keyboard.take()
        {
            k.release();
        }
        if cap == Capability::Pointer
            && let Some(p) = self.input.pointer.take()
        {
            p.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl State {
    /// Text input and data device for `seat` (first seat only).
    fn seat_extras(&mut self, qh: &QueueHandle<Self>, seat: &WlSeat) {
        if self.input.text_input.is_none()
            && let Some(m) = &self.input.ti_manager
        {
            self.input.text_input = Some(m.get_text_input(seat, qh, Ud));
        }
        if self.input.data_device.is_none()
            && let Some(m) = &self.input.dd_manager
        {
            self.input.data_device = Some(m.get_data_device(qh, seat));
        }
    }
}

impl KeyboardHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        ev: KeyEvent,
    ) {
        if self.surf.is_some() {
            self.key(&ev);
        }
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        ev: KeyEvent,
    ) {
        if self.surf.is_some() {
            self.key(&ev);
        }
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        m: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.input.mods = Mods {
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
            logo: m.logo,
        };
    }
}

impl PointerHandler for State {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for ev in events {
            if !self.ours(&ev.surface) {
                continue;
            }
            let panel = self.surf.as_ref().expect("ours").panel();
            let (x, y) = ev.position;
            let inside = panel.contains(x, y);
            let local = ShellEvent::Pointer {
                x: (x - panel.x as f64) as f32,
                y: (y - panel.y as f64) as f32,
                pressed: None,
            };
            let with = |pressed| match &local {
                ShellEvent::Pointer { x, y, .. } => ShellEvent::Pointer {
                    x: *x,
                    y: *y,
                    pressed: Some(pressed),
                },
                _ => unreachable!(),
            };
            match ev.kind {
                PointerEventKind::Motion { .. } | PointerEventKind::Enter { .. } if inside => {
                    self.pending.push(local.clone())
                }
                PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                    if inside {
                        self.input.pressed_inside = true;
                        self.pending.push(with(true));
                    } else {
                        self.pending.push(ShellEvent::Outside);
                    }
                }
                PointerEventKind::Release { button, .. }
                    if button == BTN_LEFT && self.input.pressed_inside =>
                {
                    self.input.pressed_inside = false;
                    self.pending.push(with(false));
                }
                PointerEventKind::Axis { vertical, .. } if inside => {
                    let lines = if vertical.value120 != 0 {
                        vertical.value120 as f32 / 120.0
                    } else if vertical.discrete != 0 {
                        vertical.discrete as f32
                    } else {
                        // Touchpads: ~15 px per line (libinput's wheel step).
                        (vertical.absolute / 15.0) as f32
                    };
                    if lines != 0.0 {
                        self.pending.push(ShellEvent::Scroll(lines));
                    }
                }
                _ => {}
            }
        }
    }
}

impl Dispatch2<ZwpTextInputManagerV3, State> for Ud {
    fn event(
        &self,
        _: &mut State,
        _: &ZwpTextInputManagerV3,
        _: <ZwpTextInputManagerV3 as smithay_client_toolkit::reexports::client::Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<ZwpTextInputV3, State> for Ud {
    fn event(
        &self,
        st: &mut State,
        ti: &ZwpTextInputV3,
        ev: zwp_text_input_v3::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        use zwp_text_input_v3::Event as E;
        match ev {
            E::Enter { surface } if st.ours(&surface) => {
                st.input.ime.active = true;
                ti.enable();
                ti.set_content_type(ContentHint::None, ContentPurpose::Normal);
                // Candidate window near the input row at the top of the panel.
                if let Some(s) = &st.surf {
                    let p = s.panel();
                    ti.set_cursor_rectangle(p.x as i32 + 16, p.y as i32 + 8, 1, 20);
                }
                ti.commit();
            }
            E::Leave { .. } => {
                st.input.ime = Ime::default();
                ti.disable();
                ti.commit();
            }
            E::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                st.input.ime.preedit = text.map(|t| (t, cursor_begin, cursor_end));
            }
            E::CommitString { text } => st.input.ime.commit = text,
            E::Done { .. } if st.input.ime.active => {
                // Order per protocol: (delete surrounding), commit, then the new preedit.
                if let Some(t) = st.input.ime.commit.take() {
                    st.pending.push(ShellEvent::Text(t));
                }
                let (text, cursor) = match st.input.ime.preedit.take() {
                    Some((t, b, e)) if b >= 0 && e >= 0 => (t, Some((b as usize, e as usize))),
                    Some((t, _, _)) => (t, None),
                    None => (String::new(), None),
                };
                st.pending.push(ShellEvent::Preedit { text, cursor });
            }
            _ => {}
        }
    }
}

impl DataDeviceHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<State>,
        _: &WlDataDevice,
        _: f64,
        _: f64,
        _: &WlSurface,
    ) {
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<State>, _: &WlDataDevice) {}
    fn motion(&mut self, _: &Connection, _: &QueueHandle<State>, _: &WlDataDevice, _: f64, _: f64) {
    }
    fn selection(&mut self, _: &Connection, _: &QueueHandle<State>, _: &WlDataDevice) {}
    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<State>, _: &WlDataDevice) {}
}

impl DataOfferHandler for State {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<State>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<State>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}

impl DataSourceHandler for State {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<State>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<State>,
        _: &WlDataSource,
        _: String,
        _: WritePipe,
    ) {
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<State>, _: &WlDataSource) {}
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<State>, _: &WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<State>, _: &WlDataSource) {}
    fn action(&mut self, _: &Connection, _: &QueueHandle<State>, _: &WlDataSource, _: DndAction) {}
}
