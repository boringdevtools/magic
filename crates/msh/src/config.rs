use std::collections::BTreeMap;

/// Variable space (D1: everything lives in the environment).
pub struct Vars(pub BTreeMap<String, String>);

/// Contents of `msh.toml` (T4).
pub struct Config;
