//! xdg-desktop-portal-hyprland custom picker contract (plan docs/plans/share-picker-plan.md,
//! "Contract"): parse the env lists xdph passes, print the one-line answer. Pure.

use crate::wm::Client;

/// One shareable window from `XDPH_WINDOW_SHARING_LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Win {
    /// xdph's own handle id: only valid for this run, echoed back as `window:<id>`.
    pub id: u32,
    pub class: String,
    pub title: String,
    /// Hyprland window address (`None` for 0 or the old format without `[HA>]`).
    pub addr: Option<u64>,
}

/// One output from `XDPH_OUTPUT_SHARING_LIST` (logical geometry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Out {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// What the picker answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Screen(String),
    Window(u32),
    /// Output-relative logical rect.
    Region {
        output: String,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
    },
}

/// Parse `<id>[HC>]<class>[HT>]<title>[HE>]<addr>[HA>]` entries (no separator; the addr field
/// is missing in xdph <= 1.3.9). Entries that do not parse are skipped.
pub fn parse_windows(s: &str) -> Vec<Win> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(hc) = rest.find("[HC>]") {
        let id_txt = &rest[..hc];
        let after = &rest[hc + 5..];
        let (Some(ht), Some(he)) = (after.find("[HT>]"), after.find("[HE>]")) else {
            break;
        };
        if ht > he {
            break;
        }
        let class = &after[..ht];
        let title = &after[ht + 5..he];
        let mut tail = &after[he + 5..];
        // `<digits>[HA>]` = addr; digits followed by `[HC>]` is the next entry's id.
        let mut addr = None;
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && tail[digits..].starts_with("[HA>]") {
            addr = tail[..digits].parse::<u64>().ok().filter(|a| *a != 0);
            tail = &tail[digits + 5..];
        }
        // The id is the trailing digits of what precedes (junk before it is skipped).
        let id_digits: String = {
            let mut d: Vec<char> = id_txt
                .chars()
                .rev()
                .take_while(char::is_ascii_digit)
                .collect();
            d.reverse();
            d.into_iter().collect()
        };
        if let Ok(id) = id_digits.parse::<u32>() {
            out.push(Win {
                id,
                class: class.to_string(),
                title: title.to_string(),
                addr,
            });
        }
        rest = tail;
    }
    out
}

/// Parse `<len>:<name>:<x>:<y>:<w>:<h>;` entries (`len` = byte length of the name).
pub fn parse_outputs(s: &str) -> Vec<Out> {
    let mut out = Vec::new();
    for ent in s.split(';') {
        let Some((len, rest)) = ent.split_once(':') else {
            continue;
        };
        let Ok(len) = len.parse::<usize>() else {
            continue;
        };
        let Some(name) = rest.get(..len) else {
            continue;
        };
        let Some(nums) = rest[len..].strip_prefix(':') else {
            continue;
        };
        let n: Vec<&str> = nums.split(':').collect();
        let [x, y, w, h] = n[..] else { continue };
        let (Ok(x), Ok(y), Ok(w), Ok(h)) = (x.parse(), y.parse(), w.parse(), h.parse()) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        out.push(Out {
            name: name.to_string(),
            x,
            y,
            w,
            h,
        });
    }
    out
}

fn name_ok(n: &str) -> bool {
    !n.is_empty() && !n.contains(['\r', '\n'])
}

/// `[SELECTION]<flags>/<target>\n`; `None` for a name with `\r`/`\n`, an empty name or an empty region.
pub fn selection_line(p: &Pick, restore: bool) -> Option<String> {
    let flags = if restore { "r" } else { "" };
    let target = match p {
        Pick::Screen(n) if name_ok(n) => format!("screen:{n}"),
        Pick::Window(id) => format!("window:{id}"),
        Pick::Region { output, x, y, w, h } if name_ok(output) && *w > 0 && *h > 0 => {
            format!("region:{output}@{x},{y},{w},{h}")
        }
        _ => return None,
    };
    Some(format!("[SELECTION]{flags}/{target}\n"))
}

/// Parse slurp's `-f '%o@%X,%Y,%W,%H'` output.
pub fn parse_slurp(s: &str) -> Option<Pick> {
    let (output, r) = s.trim().rsplit_once('@')?;
    let n: Vec<&str> = r.split(',').collect();
    let [x, y, w, h] = n[..] else { return None };
    let (x, y, w, h): (i32, i32, u32, u32) = (
        x.parse().ok()?,
        y.parse().ok()?,
        w.parse().ok()?,
        h.parse().ok()?,
    );
    if !name_ok(output) || w == 0 || h == 0 {
        return None;
    }
    Some(Pick::Region {
        output: output.to_string(),
        x,
        y,
        w,
        h,
    })
}

/// xdph replaces `' " $` and backtick by spaces and `>]` by `> ` in class and title.
fn sanitize(s: &str) -> String {
    s.replace(['\'', '"', '$', '`'], " ").replace(">]", "> ")
}

/// For each window the Hyprland `stableId` of the matching client: by `addr` (client id is the
/// hex address), else by a unique class+title match (compared after xdph's sanitising).
pub fn join(wins: &[Win], clients: &[Client]) -> Vec<Option<String>> {
    wins.iter()
        .map(|w| {
            let hit = match w.addr {
                Some(a) => clients.iter().find(|c| addr_of(&c.id) == Some(a)),
                None => {
                    let mut it = clients
                        .iter()
                        .filter(|c| sanitize(&c.class) == w.class && sanitize(&c.title) == w.title);
                    match (it.next(), it.next()) {
                        (Some(c), None) => Some(c),
                        _ => None,
                    }
                }
            };
            hit.and_then(|c| c.toplevel.clone())
        })
        .collect()
}

fn addr_of(id: &str) -> Option<u64> {
    u64::from_str_radix(id.strip_prefix("0x").unwrap_or(id), 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(id: &str, class: &str, title: &str, st: Option<&str>) -> Client {
        Client {
            id: id.into(),
            title: title.into(),
            class: class.into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            focused: false,
            toplevel: st.map(String::from),
            visible: true,
        }
    }

    // Port of xdph's `parsePickerSelection` (flags up to `/`, target after, cut at CR/LF).
    fn xdph_parse(out: &str) -> Option<(String, String)> {
        let i = out.find("[SELECTION]")?;
        let r = &out[i + 11..];
        let (flags, t) = r.split_once('/')?;
        let end = t.find(['\r', '\n'])?; // the newline is required
        Some((flags.to_string(), t[..end].to_string()))
    }

    #[test]
    fn windows_new_format() {
        let s = "1234[HC>]google-chrome[HT>]Meet - a[HE>]94000000001234[HA>]77[HC>]kitty[HT>]~[HE>]0[HA>]";
        let w = parse_windows(s);
        assert_eq!(w.len(), 2);
        assert_eq!(
            w[0],
            Win {
                id: 1234,
                class: "google-chrome".into(),
                title: "Meet - a".into(),
                addr: Some(94000000001234)
            }
        );
        assert_eq!((w[1].id, w[1].addr), (77, None)); // addr 0
    }

    #[test]
    fn windows_old_format_and_empty() {
        let s = "5[HC>]a[HT>]t1[HE>]6[HC>]b[HT>]t2[HE>]";
        let w = parse_windows(s);
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].id, w[0].addr, w[1].id), (5, None, 6));
        assert_eq!(w[1].title, "t2");
        assert!(parse_windows("").is_empty());
        assert!(parse_windows("garbage").is_empty());
    }

    #[test]
    fn windows_bad_entries_skipped_and_sanitised_title() {
        let s = "x[HC>]a[HT>]t[HE>]1[HA>]9[HC>]c[HT>]a> b  c[HE>]2[HA>]";
        let w = parse_windows(s);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].id, 9);
        assert_eq!(w[0].title, "a> b  c");
        assert_eq!(w[0].addr, Some(2));
        // id too large for u32
        assert!(parse_windows("99999999999[HC>]a[HT>]t[HE>]").is_empty());
    }

    #[test]
    fn outputs() {
        let o = parse_outputs("4:DP-1:0:0:1920:1080;8:HDMI-A-1:1920:-100:2560:1440;");
        assert_eq!(o.len(), 2);
        assert_eq!(o[1].name, "HDMI-A-1");
        assert_eq!((o[1].x, o[1].y, o[1].w, o[1].h), (1920, -100, 2560, 1440));
        // name containing a colon, bad entries
        let o = parse_outputs("4:a:b:0:0:10:10;zz;3:x:1:2;");
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].name, "a:b");
        assert!(parse_outputs("").is_empty());
    }

    #[test]
    fn selection_round_trip() {
        let cases = [
            (Pick::Screen("DP-1".into()), false, "", "screen:DP-1"),
            (Pick::Window(42), true, "r", "window:42"),
            (
                Pick::Region {
                    output: "DP-1".into(),
                    x: 10,
                    y: -5,
                    w: 300,
                    h: 200,
                },
                true,
                "r",
                "region:DP-1@10,-5,300,200",
            ),
        ];
        for (p, r, flags, target) in cases {
            let l = selection_line(&p, r).unwrap();
            assert!(l.ends_with('\n'));
            assert_eq!(l, format!("[SELECTION]{flags}/{target}\n"));
            assert_eq!(
                xdph_parse(&l),
                Some((flags.to_string(), target.to_string()))
            );
        }
    }

    #[test]
    fn selection_refuses_bad_names() {
        assert!(selection_line(&Pick::Screen("a\nb".into()), false).is_none());
        assert!(selection_line(&Pick::Screen("a\rb".into()), false).is_none());
        assert!(selection_line(&Pick::Screen(String::new()), false).is_none());
        let r = |w, h| Pick::Region {
            output: "o".into(),
            x: 0,
            y: 0,
            w,
            h,
        };
        assert!(selection_line(&r(0, 5), false).is_none());
        assert!(selection_line(&r(5, 0), false).is_none());
        assert!(selection_line(&r(5, 5), false).is_some());
    }

    #[test]
    fn slurp() {
        assert_eq!(
            parse_slurp("DP-1@10,20,300,200\n"),
            Some(Pick::Region {
                output: "DP-1".into(),
                x: 10,
                y: 20,
                w: 300,
                h: 200
            })
        );
        assert!(parse_slurp("DP-1@10,20,0,200").is_none());
        assert!(parse_slurp("10,20,3,2").is_none());
        assert!(parse_slurp("").is_none());
        assert!(parse_slurp("a@1,2,3").is_none());
    }

    #[test]
    fn join_by_addr_then_unique_title() {
        let clients = [
            client("0x10", "kitty", "a", Some("s-kitty-a")),
            client("0x20", "kitty", "a", Some("s-kitty-a2")),
            client("0x30", "foot", "it's", Some("s-foot")),
            client("0x40", "nost", "n", None),
        ];
        let w = |id, class: &str, title: &str, addr| Win {
            id,
            class: class.into(),
            title: title.into(),
            addr,
        };
        let wins = [
            w(1, "kitty", "a", Some(0x20)), // by addr
            w(2, "kitty", "a", None),       // duplicate: none
            w(3, "foot", "it s", None),     // unique, sanitised
            w(4, "nost", "n", Some(0x40)),  // no stableId
            w(5, "gone", "x", Some(0x99)),  // no client
        ];
        assert_eq!(
            join(&wins, &clients),
            vec![
                Some("s-kitty-a2".into()),
                None,
                Some("s-foot".into()),
                None,
                None
            ]
        );
    }
}
