//! "Just say it" helpers: find elements by text, list installed apps, resolve
//! user folders. Pure functions over strings, so all of it is unit tested.

use crate::tree::{Node, Snapshot};
use std::collections::BTreeMap;

/// Lower case without diacritics and with collapsed spaces, so "Stažené",
/// "stazene" and "STAŽENÉ " compare equal. Covers Czech, Slovak, German and
/// the usual Latin-1/Latin-2 letters; anything else is kept as is.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ą' => 'a',
            'č' | 'ć' | 'ç' => 'c',
            'ď' => 'd',
            'é' | 'è' | 'ê' | 'ë' | 'ě' | 'ę' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ĺ' | 'ľ' | 'ł' => 'l',
            'ň' | 'ń' | 'ñ' => 'n',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ő' => 'o',
            'ř' | 'ŕ' => 'r',
            'š' | 'ś' => 's',
            'ť' => 't',
            'ú' | 'ù' | 'û' | 'ü' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ž' | 'ź' | 'ż' => 'z',
            '\u{2026}' => '.',
            c => c,
        };
        if c.is_whitespace() || c == '&' {
            // '&' marks the mnemonic in Qt labels ("&File")
            if c.is_whitespace() && !out.is_empty() {
                space = true;
            }
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    out
}

/// How well `node` matches the folded query: 0 = no match, higher is better.
fn score(node: &Node, q: &str) -> u32 {
    let name = fold(&node.name);
    let text = fold(&node.text);
    let base = if name == q {
        100
    } else if name.trim_end_matches(['.', ':']) == q {
        95
    } else if name.starts_with(q) {
        70
    } else if name.contains(q) {
        50
    } else if !text.is_empty() && text.contains(q) {
        30
    } else {
        return 0;
    };
    // Prefer things you can act on and that are not disabled.
    let mut s: u32 = base;
    if !node.actions.is_empty() || node.editable {
        s += 3;
    }
    if node.states.contains("disabled") {
        s = s.saturating_sub(20).max(1);
    }
    s
}

/// Elements whose name (or text) matches `query`, best first. `role` filters
/// by a role substring ("button" matches "push button"). Ties keep tree order.
pub fn find_nodes<'a>(snap: &'a Snapshot, query: &str, role: Option<&str>) -> Vec<&'a Node> {
    let q = fold(query);
    if q.is_empty() {
        return vec![];
    }
    let role = role.map(fold).filter(|r| !r.is_empty());
    let mut hits: Vec<(u32, usize, &Node)> = snap
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| role.as_ref().is_none_or(|r| fold(&n.role).contains(r.as_str())))
        .map(|(i, n)| (score(n, &q), i, n))
        .filter(|(s, _, _)| *s > 0)
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, _, n)| n).collect()
}

/// The one element to act on for `query`, or why there is none.
/// Several equally good matches are ambiguous unless they are the same
/// element twice in a row (a label and its button with one name).
pub fn pick<'a>(snap: &'a Snapshot, query: &str, role: Option<&str>) -> Result<&'a Node, String> {
    let hits = find_nodes(snap, query, role);
    let q = fold(query);
    let Some(first) = hits.first() else {
        return Err(format!("nothing matches '{query}'"));
    };
    let best = score(first, &q);
    let same: Vec<&&Node> = hits.iter().filter(|n| score(n, &q) == best).collect();
    if same.len() == 1 {
        return Ok(first);
    }
    let list: Vec<String> = same.iter().take(8).map(|n| n.render()).collect();
    Err(format!("{} elements match '{query}' equally well, pick one by id:\n{}", same.len(), list.join("\n")))
}

/// One application from a `.desktop` file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct App {
    pub id: String,
    pub name: String,
    /// Name in the user's language, when the file has one.
    pub local_name: String,
    pub generic: String,
    pub keywords: String,
}

/// Parse the `[Desktop Entry]` group of a `.desktop` file. `lang` is the
/// language part of the locale ("cs"). Hidden and non-application entries
/// give `None`.
pub fn parse_desktop(id: &str, content: &str, lang: &str) -> Option<App> {
    let mut in_entry = false;
    let mut kv: BTreeMap<String, String> = BTreeMap::new();
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            kv.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
        }
    }
    let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
    if get("Type") != "Application" || get("NoDisplay") == "true" || get("Hidden") == "true" {
        return None;
    }
    let local = |k: &str| kv.get(&format!("{k}[{lang}]")).cloned().unwrap_or_default();
    let name = get("Name");
    if name.is_empty() {
        return None;
    }
    let local_name = local("Name");
    Some(App {
        id: id.strip_suffix(".desktop").unwrap_or(id).to_string(),
        local_name: if local_name == name { String::new() } else { local_name },
        name,
        generic: { let g = local("GenericName"); if g.is_empty() { get("GenericName") } else { g } },
        keywords: format!("{};{}", get("Keywords"), local("Keywords")),
    })
}

impl App {
    pub fn matches(&self, query: &str) -> bool {
        let q = fold(query);
        q.is_empty() || [&self.id, &self.name, &self.local_name, &self.generic, &self.keywords].iter().any(|s| fold(s).contains(&q))
    }

    pub fn line(&self) -> String {
        let mut s = format!("{}  ({}", self.id, self.name);
        if !self.local_name.is_empty() {
            s += &format!(" / {}", self.local_name);
        }
        if !self.generic.is_empty() {
            s += &format!(", {}", self.generic);
        }
        s + ")"
    }
}

/// `XDG_*_DIR` entries of `~/.config/user-dirs.dirs` as (key, absolute path),
/// e.g. ("DOWNLOAD", "/home/u/Stažené").
pub fn parse_user_dirs(content: &str, home: &str) -> Vec<(String, String)> {
    content
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let (k, v) = l.split_once('=')?;
            let key = k.strip_prefix("XDG_")?.strip_suffix("_DIR")?;
            let v = v.trim().trim_matches('"').replace("$HOME", home);
            Some((key.to_string(), v))
        })
        .collect()
}

/// English and Czech words for the user folders, mapped to the XDG key.
const FOLDER_WORDS: &[(&str, &str)] = &[
    ("downloads", "DOWNLOAD"), ("download", "DOWNLOAD"), ("stazene", "DOWNLOAD"), ("stahovani", "DOWNLOAD"),
    ("documents", "DOCUMENTS"), ("dokumenty", "DOCUMENTS"),
    ("pictures", "PICTURES"), ("obrazky", "PICTURES"),
    ("music", "MUSIC"), ("hudba", "MUSIC"),
    ("videos", "VIDEOS"), ("videa", "VIDEOS"),
    ("desktop", "DESKTOP"), ("plocha", "DESKTOP"),
    ("templates", "TEMPLATES"), ("sablony", "TEMPLATES"),
    ("public", "PUBLICSHARE"), ("verejne", "PUBLICSHARE"),
];

/// Resolve a user-folder word ("Stažené", "downloads") or "~" to a path.
/// Anything else is returned unchanged.
pub fn resolve_folder(path: &str, dirs: &[(String, String)], home: &str) -> String {
    let f = fold(path.trim_end_matches('/'));
    if f == "~" || f == "home" || f == "domov" || f == "domovska slozka" {
        return home.to_string();
    }
    if let Some((_, key)) = FOLDER_WORDS.iter().find(|(w, _)| *w == f) {
        if let Some((_, p)) = dirs.iter().find(|(k, _)| k == key) {
            return p.clone();
        }
    }
    path.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::node;

    fn snap(nodes: Vec<Node>) -> Snapshot {
        Snapshot { window_title: "Stažené — Dolphin".into(), app: "dolphin".into(), nodes, ..Default::default() }
    }

    #[test]
    fn fold_ignores_case_diacritics_mnemonics_and_spaces() {
        assert_eq!(fold("  Stažené  soubory "), "stazene soubory");
        assert_eq!(fold("&Soubor"), "soubor");
        assert_eq!(fold("Uložit…"), "ulozit.");
        assert_eq!(fold("ŘÍJEN ůů"), "rijen uu");
    }

    #[test]
    fn find_ranks_exact_then_prefix_then_contains() {
        let mut b = node(3, "push button", "Seřadit", (0.0, 0.0, 10.0, 10.0), &[]);
        b.actions = vec!["Press".into()];
        let s = snap(vec![
            node(1, "label", "Seřadit podle data", (0.0, 0.0, 10.0, 10.0), &[]),
            node(2, "menu item", "Neseřazeno", (0.0, 0.0, 10.0, 10.0), &[]),
            b,
            node(4, "list item", "report.pdf", (0.0, 0.0, 10.0, 10.0), &[]),
        ]);
        let ids: Vec<u32> = find_nodes(&s, "seradit", None).iter().map(|n| n.id).collect();
        assert_eq!(ids, [3, 1]);
        assert_eq!(find_nodes(&s, "serazeno", None)[0].id, 2);
        assert_eq!(find_nodes(&s, "seradit", Some("button")).len(), 1);
        assert!(find_nodes(&s, "", None).is_empty());
        assert_eq!(pick(&s, "Seřadit", None).unwrap().id, 3);
        assert!(pick(&s, "nic takového", None).unwrap_err().starts_with("nothing matches"));
    }

    #[test]
    fn pick_refuses_ties_and_lists_them() {
        let s = snap(vec![
            node(1, "push button", "Otevřít", (0.0, 0.0, 10.0, 10.0), &[]),
            node(2, "push button", "Otevřít", (20.0, 0.0, 10.0, 10.0), &[]),
        ]);
        let e = pick(&s, "otevrit", None).unwrap_err();
        assert!(e.starts_with("2 elements match"), "{e}");
        assert!(e.contains("[1] push button") && e.contains("[2] push button"), "{e}");
    }

    #[test]
    fn disabled_elements_rank_lower_and_text_matches_last() {
        let mut t = node(2, "text", "", (0.0, 0.0, 10.0, 10.0), &[]);
        t.text = "hledaný výraz".into();
        let s = snap(vec![node(1, "push button", "Hledat", (0.0, 0.0, 10.0, 10.0), &["disabled"]), t,
                          node(3, "push button", "Hledat", (0.0, 0.0, 10.0, 10.0), &[])]);
        assert_eq!(pick(&s, "hledat", None).unwrap().id, 3);
        assert_eq!(find_nodes(&s, "vyraz", None)[0].id, 2);
    }

    #[test]
    fn desktop_files() {
        let f = "[Desktop Entry]\nType=Application\nName=Dolphin\nName[cs]=Dolphin\nGenericName=File Manager\nGenericName[cs]=Správce souborů\nKeywords=files;folders\n\n[Desktop Action new]\nName=New Window\n";
        let a = parse_desktop("org.kde.dolphin.desktop", f, "cs").unwrap();
        assert_eq!(a.id, "org.kde.dolphin");
        assert_eq!(a.local_name, "", "same as Name");
        assert_eq!(a.generic, "Správce souborů");
        assert!(a.matches("spravce") && a.matches("folders") && a.matches("dolphin") && !a.matches("kalkulacka"));
        assert_eq!(a.line(), "org.kde.dolphin  (Dolphin, Správce souborů)");
        assert!(parse_desktop("x", "[Desktop Entry]\nType=Application\nName=X\nNoDisplay=true\n", "cs").is_none());
        assert!(parse_desktop("x", "[Desktop Entry]\nType=Link\nName=X\n", "cs").is_none());
        let k = parse_desktop("org.kde.kcalc", "[Desktop Entry]\nType=Application\nName=KCalc\nName[cs]=Kalkulačka\n", "cs").unwrap();
        assert!(k.matches("kalkulacka"));
        assert_eq!(k.line(), "org.kde.kcalc  (KCalc / Kalkulačka)");
    }

    #[test]
    fn user_folders_resolve_in_czech_and_english() {
        let dirs = parse_user_dirs("# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Stažené\"\nXDG_DOCUMENTS_DIR=\"$HOME/Dokumenty\"\n", "/home/u");
        assert_eq!(dirs[0], ("DOWNLOAD".to_string(), "/home/u/Stažené".to_string()));
        assert_eq!(resolve_folder("Stažené", &dirs, "/home/u"), "/home/u/Stažené");
        assert_eq!(resolve_folder("downloads/", &dirs, "/home/u"), "/home/u/Stažené");
        assert_eq!(resolve_folder("dokumenty", &dirs, "/home/u"), "/home/u/Dokumenty");
        assert_eq!(resolve_folder("~", &dirs, "/home/u"), "/home/u");
        assert_eq!(resolve_folder("hudba", &dirs, "/home/u"), "hudba", "unknown key stays");
        assert_eq!(resolve_folder("/tmp/x", &dirs, "/home/u"), "/tmp/x");
    }
}
