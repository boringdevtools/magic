//! Effects a plugin asks the host to perform (`{"type":"effect","do":…}`, plan section 3).

use serde::{Deserialize, Serialize};

fn is_false(b: &bool) -> bool {
    !*b
}

/// The `do` of an `effect` message with its arguments. Results come back as `effect_result`
/// when the message carried a `rid`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Effect {
    /// http, https or mailto only.
    OpenUrl {
        url: String,
    },
    /// Survives hide (`wl-copy` detached, then `xclip`, `pbcopy`).
    Copy {
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        keep: bool,
        /// Marked for clipboard managers (password-manager hint); the palette's own history
        /// skips it.
        #[serde(default, skip_serializing_if = "is_false")]
        secret: bool,
    },
    /// Best effort.
    Notify {
        title: String,
        body: String,
    },
    RunTerminal {
        argv: Vec<String>,
    },
    /// Result `{code, last_stderr}`.
    RunBackground {
        argv: Vec<String>,
        #[serde(default)]
        notify: bool,
    },
    /// Result: string or null.
    SecretGet {
        name: String,
    },
    /// The value is typed into a host masked prompt, never sent by the plugin. Result: bool.
    /// `value` is host-internal (a built-in mode that already ran its own masked prompt step);
    /// the daemon ignores it for plugin modes.
    SecretSet {
        name: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    /// Never overwrites. Result: saved path or null.
    SaveAs {
        suggested: String,
        text: String,
    },
    Hide,
    OpenView {
        view: String,
    },
    SetQuery {
        text: String,
    },
    /// The host re-sends the current `query` for that mode.
    Refresh {
        mode: String,
    },
    /// Type `text` into the window focused before the palette (cap `type_text`, permission
    /// `input`). Result `{"typed":true}` or `{"typed":false,"copied":true}`.
    TypeText {
        text: String,
        #[serde(default)]
        how: TypeHow,
    },
}

/// `type_text` `how`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypeHow {
    /// Key events (wtype, ydotool type).
    #[default]
    Type,
    /// Copy, then the paste key (`[input] paste_key`).
    Paste,
}

impl Effect {
    /// The wire name of `do`.
    pub fn name(&self) -> &'static str {
        match self {
            Effect::OpenUrl { .. } => "open_url",
            Effect::Copy { .. } => "copy",
            Effect::Notify { .. } => "notify",
            Effect::RunTerminal { .. } => "run_terminal",
            Effect::RunBackground { .. } => "run_background",
            Effect::SecretGet { .. } => "secret_get",
            Effect::SecretSet { .. } => "secret_set",
            Effect::SaveAs { .. } => "save_as",
            Effect::Hide => "hide",
            Effect::OpenView { .. } => "open_view",
            Effect::SetQuery { .. } => "set_query",
            Effect::Refresh { .. } => "refresh",
            Effect::TypeText { .. } => "type_text",
        }
    }

    /// The manifest permission this effect needs (checked for declarative plugins, shown at
    /// consent for the rest). `None`: needs no permission (it only acts on the host UI, or the
    /// user picks the target, as with `save_as`).
    pub fn permission(&self) -> Option<Perm<'_>> {
        match self {
            Effect::RunTerminal { argv } | Effect::RunBackground { argv, .. } => {
                Some(Perm::Run(argv.first().map_or("", String::as_str)))
            }
            Effect::SecretGet { name } | Effect::SecretSet { name, .. } => Some(Perm::Secret(name)),
            Effect::TypeText { .. } => Some(Perm::Input),
            _ => None,
        }
    }

    /// The host capability (`hello.caps`) this effect needs, if any.
    pub fn cap(&self) -> Option<&'static str> {
        match self {
            Effect::Copy { .. } => Some(super::CAP_CLIPBOARD),
            Effect::Notify { .. } => Some(super::CAP_NOTIFY),
            Effect::RunTerminal { .. } => Some(super::CAP_TERMINAL),
            Effect::SecretGet { .. } | Effect::SecretSet { .. } => Some(super::CAP_SECRETS),
            Effect::SaveAs { .. } => Some(super::CAP_SAVE_AS),
            Effect::OpenView { .. } => Some(super::CAP_EDITOR),
            Effect::TypeText { .. } => Some(super::CAP_TYPE_TEXT),
            _ => None,
        }
    }
}

/// A `[permissions]` entry an effect needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Perm<'a> {
    /// `permissions.run` must list this program (argv[0]).
    Run(&'a str),
    /// `permissions.secrets` must list this name.
    Secret(&'a str),
    /// `permissions.input = true` (types into other windows).
    Input,
}
