// src/config.rs — ProffieOS config parsing, per-blade-count storage, generation
//
// A config file is split into three parts:
//   top      everything up to and including the `{` of `Preset blade[] = {`
//   presets  `{ "N-LEAF;common", "track", StylePtr<..>(), ..., "Display" },`
//   bottom   everything from the `}` closing the preset array to end of file
//
// For every blade count (number of StylePtr entries in a preset) one store file
// is kept: `<library parent>/configs/blades_<N>.toml`. Presets are keyed by the
// soundfont's LEAF folder name (the number prefix in the config is discarded and
// re-created from the profile's slot order at export time).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::library::{export_name, leaf_is_ambiguous, SoundFont};

// ─── Stored data ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPreset {
    /// Text after `;` in the folder string (normally `common`).
    pub flags: String,
    pub track: String,
    /// Cosmetic display name, raw (may contain a literal `\n`).
    pub display: String,
    /// One raw `StylePtr<...>()` block per blade (comments preserved).
    pub styles: Vec<String>,
    /// File name the preset was imported from.
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigStore {
    pub blades: usize,
    #[serde(default)]
    pub crlf: bool,
    pub top: String,
    pub bottom: String,
    /// leaf folder name -> preset
    #[serde(default)]
    pub presets: BTreeMap<String, StoredPreset>,
}

impl ConfigStore {
    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("Cannot create {}", dir.display()))?;
        let path = store_path(dir, self.blades);
        let text = toml::to_string_pretty(self).context("Failed to serialize config store")?;
        std::fs::write(&path, text)
            .with_context(|| format!("Failed to write {}", path.display()))?;
        Ok(())
    }

    /// Case-insensitive lookup: `Maul`, `maul` and `MAUL` are the same font.
    pub fn get_preset(&self, leaf: &str) -> Option<&StoredPreset> {
        let want = leaf.to_lowercase();
        self.presets.iter().find(|(k, _)| k.to_lowercase() == want).map(|(_, v)| v)
    }


}

pub fn configs_dir(library_path: &Path) -> PathBuf {
    library_path.parent().unwrap_or(library_path).join("configs")
}

/// Default folder offered when browsing for a config file to upload.
pub fn config_library_dir(library_path: &Path) -> PathBuf {
    configs_dir(library_path).join("config_library")
}

pub fn store_path(dir: &Path, blades: usize) -> PathBuf {
    dir.join(format!("blades_{blades}.toml"))
}

/// Load every `blades_<N>.toml` found in `dir`.
pub fn load_all_stores(dir: &Path) -> BTreeMap<usize, ConfigStore> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(n) = name
            .strip_prefix("blades_")
            .and_then(|r| r.strip_suffix(".toml"))
            .and_then(|r| r.parse::<usize>().ok())
        else {
            continue;
        };
        if let Ok(text) = std::fs::read_to_string(e.path()) {
            if let Ok(store) = toml::from_str::<ConfigStore>(&text) {
                out.insert(n, store);
            }
        }
    }
    out
}

pub fn font_leaf(font: &SoundFont) -> Option<String> {
    font.path.file_name().map(|n| n.to_string_lossy().to_string())
}

/// Find the stored preset for a font. Entries are keyed by the font's library
/// name (case-insensitive). Older stores keyed by leaf are still honoured, but
/// only when that leaf is unique in the library.
pub fn preset_for<'a>(store: &'a ConfigStore, library: &[SoundFont], font: &SoundFont) -> Option<&'a StoredPreset> {
    store.get_preset(&font.name).or_else(|| {
        if leaf_is_ambiguous(font, library) {
            None
        } else {
            font_leaf(font).and_then(|l| store.get_preset(&l))
        }
    })
}

// ─── Parsing ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ParsedPreset {
    pub leaf: String,
    pub flags: String,
    pub track: String,
    pub display: String,
    pub styles: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedConfig {
    pub top: String,
    pub bottom: String,
    pub crlf: bool,
    pub blades: usize,
    pub presets: Vec<ParsedPreset>,
    pub warnings: Vec<String>,
}

fn skip_string(b: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

fn skip_block_comment(b: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    while i + 1 < b.len() {
        if b[i] == b'*' && b[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    b.len()
}

fn skip_line_comment(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i] != b'\n' {
        i += 1;
    }
    i
}

fn strip_comments(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let e = skip_string(b, i);
                out.extend_from_slice(&b[i..e]);
                i = e;
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'/' => i = skip_line_comment(b, i),
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                i = skip_block_comment(b, i);
                out.push(b' ');
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Split the body of one `{ ... }` preset into its top-level comma-separated
/// items (raw text, comments included). Returns (index of closing `}`, items).
fn split_items(src: &str, start: usize) -> Option<(usize, Vec<String>)> {
    let b = src.as_bytes();
    let (mut i, mut item_start) = (start, start);
    let (mut angle, mut paren) = (0i32, 0i32);
    let mut items = Vec::new();
    while i < b.len() {
        match b[i] {
            b'"' => {
                i = skip_string(b, i);
                continue;
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'/' => {
                i = skip_line_comment(b, i);
                continue;
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                i = skip_block_comment(b, i);
                continue;
            }
            b'<' => angle += 1,
            b'>' => angle -= 1,
            b'(' => paren += 1,
            b')' => paren -= 1,
            b',' if angle <= 0 && paren <= 0 => {
                items.push(src[item_start..i].to_string());
                item_start = i + 1;
            }
            b'}' if angle <= 0 && paren <= 0 => {
                items.push(src[item_start..i].to_string());
                return Some((i, items));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1].to_string()
    } else {
        s.trim_matches('"').to_string()
    }
}

/// `"12-CHOSEN_HERO"` -> `"CHOSEN_HERO"` (leading `<digits>-` removed).
pub fn leaf_from_folder(folder: &str) -> String {
    let t = folder.trim().trim_start_matches(|c: char| c.is_ascii_digit());
    if t.len() < folder.trim().len() {
        if let Some(rest) = t.strip_prefix('-') {
            return rest.to_string();
        }
    }
    folder.trim().to_string()
}

pub fn parse_config(text: &str) -> Result<ParsedConfig> {
    let crlf = text.contains("\r\n");
    let src = text.replace("\r\n", "\n");
    let b = src.as_bytes();

    let key = src
        .find("Preset blade[]")
        .context("No `Preset blade[]` array found in this file")?;
    let open = key
        + src[key..]
            .find('{')
            .context("`Preset blade[]` has no opening brace")?;

    let mut raw_presets: Vec<Vec<String>> = Vec::new();
    let mut i = open + 1;
    let array_close;
    loop {
        if i >= b.len() {
            bail!("Preset array is never closed");
        }
        match b[i] {
            b'/' if i + 1 < b.len() && b[i + 1] == b'/' => i = skip_line_comment(b, i),
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => i = skip_block_comment(b, i),
            b'"' => i = skip_string(b, i),
            b'{' => {
                let (end, items) =
                    split_items(&src, i + 1).context("A preset is never closed")?;
                raw_presets.push(items);
                i = end + 1;
            }
            b'}' => {
                array_close = i;
                break;
            }
            _ => i += 1,
        }
    }

    let mut warnings = Vec::new();
    let mut presets = Vec::new();
    for (n, items) in raw_presets.iter().enumerate() {
        let mut strings: Vec<String> = Vec::new();
        let mut styles: Vec<String> = Vec::new();
        for raw in items {
            let sans = strip_comments(raw);
            let sans = sans.trim().trim_start_matches('\\').trim();
            if sans.is_empty() {
                continue;
            }
            if sans.starts_with('"') {
                strings.push(unquote(sans));
            } else if sans.starts_with("StylePtr") {
                styles.push(raw.trim().trim_start_matches('\\').trim().to_string());
            } else {
                let snip: String = sans.chars().take(30).collect();
                warnings.push(format!("Preset #{}: unrecognized item `{snip}`", n + 1));
            }
        }
        if strings.len() != 3 {
            warnings.push(format!(
                "Preset #{} skipped: expected 3 strings (font, track, name), found {}",
                n + 1,
                strings.len()
            ));
            continue;
        }
        let header = strings[0].clone();
        let (folder, flags) = header.split_once(';').unwrap_or((header.as_str(), "common"));
        presets.push(ParsedPreset {
            leaf: leaf_from_folder(folder),
            flags: flags.trim().to_string(),
            track: strings[1].clone(),
            display: strings[2].clone(),
            styles,
        });
    }

    if presets.is_empty() {
        bail!("No presets could be read from this file");
    }

    // Blade count = most common StylePtr count; presets that disagree are skipped.
    let mut tally: HashMap<usize, usize> = HashMap::new();
    for p in &presets {
        *tally.entry(p.styles.len()).or_default() += 1;
    }
    let blades = tally
        .iter()
        .max_by_key(|(n, c)| (**c, **n))
        .map(|(n, _)| *n)
        .unwrap_or(0);
    if blades == 0 {
        bail!("No StylePtr entries found in any preset");
    }
    presets.retain(|p| {
        if p.styles.len() == blades {
            true
        } else {
            warnings.push(format!(
                "Skipped {} — it has {} blade styles, the file mostly has {blades}",
                p.leaf,
                p.styles.len()
            ));
            false
        }
    });

    Ok(ParsedConfig {
        top: src[..=open].to_string(),
        bottom: src[array_close..].to_string(),
        crlf,
        blades,
        presets,
        warnings,
    })
}

// ─── Import ───────────────────────────────────────────────────────────────────

fn norm(s: &str) -> String {
    s.lines().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// (top differs, bottom differs) between a stored template and a new upload.
pub fn template_diff(store: &ConfigStore, parsed: &ParsedConfig) -> (bool, bool) {
    (norm(&store.top) != norm(&parsed.top), norm(&store.bottom) != norm(&parsed.bottom))
}

#[derive(Debug, Default)]
pub struct ImportReport {
    pub added: Vec<String>,
    pub overwritten: Vec<String>,
    /// (config name, reason)
    pub unmatched: Vec<(String, String)>,
    pub templates_replaced: bool,
    pub warnings: Vec<String>,
}

/// Merge a parsed config into the store for its blade count.
/// Presets whose leaf matches a library font are stored (overwriting any earlier
/// entry for that font at this blade count); the rest are reported as unmatched.
pub fn apply_import(
    existing: Option<ConfigStore>,
    parsed: &ParsedConfig,
    library: &[SoundFont],
    source: &str,
    replace_templates: bool,
) -> (ConfigStore, ImportReport) {
    // config name (export name, lower-cased) -> library font
    let by_name: HashMap<String, &SoundFont> =
        library.iter().map(|f| (export_name(f, library).to_lowercase(), f)).collect();
    let mut report = ImportReport { warnings: parsed.warnings.clone(), ..Default::default() };

    let mut store = existing.unwrap_or_else(|| ConfigStore {
        blades: parsed.blades,
        crlf: parsed.crlf,
        top: parsed.top.clone(),
        bottom: parsed.bottom.clone(),
        presets: BTreeMap::new(),
    });
    if replace_templates {
        store.top = parsed.top.clone();
        store.bottom = parsed.bottom.clone();
        store.crlf = parsed.crlf;
        report.templates_replaced = true;
    }

    let mut seen: HashSet<String> = HashSet::new();
    for p in &parsed.presets {
        if !seen.insert(p.leaf.to_lowercase()) {
            report.warnings.push(format!("{} appears more than once in the file; the last one wins", p.leaf));
        }
        let Some(font) = by_name.get(&p.leaf.to_lowercase()).copied() else {
            // Explain ambiguity: the config used a bare leaf shared by several fonts.
            let same_leaf: Vec<&SoundFont> = library
                .iter()
                .filter(|f| font_leaf(f).map(|l| l.eq_ignore_ascii_case(&p.leaf)).unwrap_or(false))
                .collect();
            let reason = if same_leaf.len() > 1 {
                format!(
                    "ambiguous — several fonts share this folder name; use {}",
                    same_leaf.iter().map(|f| export_name(f, library)).collect::<Vec<_>>().join(" or ")
                )
            } else {
                "no matching soundfont in the library".to_string()
            };
            report.unmatched.push((p.leaf.to_uppercase(), reason));
            continue;
        };
        let sp = StoredPreset {
            flags: p.flags.clone(),
            track: p.track.clone(),
            display: p.display.clone(),
            styles: p.styles.clone(),
            source: source.to_string(),
        };
        // Drop any earlier entry for this font (any casing, or legacy leaf key).
        let full = font.name.to_lowercase();
        let leaf_key = if leaf_is_ambiguous(font, library) { None } else { font_leaf(font).map(|l| l.to_lowercase()) };
        let old_keys: Vec<String> = store
            .presets
            .keys()
            .filter(|k| {
                let k = k.to_lowercase();
                k == full || Some(&k) == leaf_key.as_ref()
            })
            .cloned()
            .collect();
        let existed = !old_keys.is_empty();
        for k in old_keys {
            store.presets.remove(&k);
        }
        store.presets.insert(font.name.to_uppercase(), sp);
        let label = export_name(font, library);
        if existed {
            report.overwritten.push(label);
        } else {
            report.added.push(label);
        }
    }
    (store, report)
}

// ─── Generation ───────────────────────────────────────────────────────────────

/// Profile fonts that cannot be put in a generated config (not in the library,
/// or no preset stored for them at this blade count).
pub fn missing_for_profile(store: &ConfigStore, library: &[SoundFont], fonts: &[String]) -> Vec<String> {
    fonts
        .iter()
        .filter_map(|name| match library.iter().find(|f| &f.name == name) {
            None => Some(format!("{name} (not in library)")),
            Some(f) => {
                if preset_for(store, library, f).is_some() {
                    None
                } else {
                    Some(name.clone())
                }
            }
        })
        .collect()
}

/// Build a complete config. `fonts` is the profile order: index 0 = slot 1.
/// Preset folder names become `<slot>-<LEAF>;<flags>`, matching the export folders.
pub fn generate_config(store: &ConfigStore, library: &[SoundFont], fonts: &[String]) -> Result<String> {
    let mut body = String::new();
    for (slot, name) in fonts.iter().enumerate() {
        let font = library
            .iter()
            .find(|f| &f.name == name)
            .with_context(|| format!("{name} is not in the library"))?;
        let leaf = export_name(font, library);
        let p = preset_for(store, library, font)
            .with_context(|| format!("No {}-blade config stored for {name}", store.blades))?;

        body.push_str(&format!("    {{   \"{}-{};{}\", \"{}\",\n", slot + 1, leaf, p.flags, p.track));
        for style in &p.styles {
            body.push_str("\n        ");
            body.push_str(style);
            body.push_str(",\n");
        }
        body.push_str(&format!("\n    \"{}\"\n    }},\n\n", p.display));
    }

    let mut out = format!("{}\n\n{}{}", store.top.trim_end(), body, store.bottom);
    if store.crlf {
        out = out.replace('\n', "\r\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "#ifdef CONFIG_PRESETS\r\nPreset blade[] = {\r\n\
    {   \"1-ALPHA;common\", \"tracks/a.wav\",\\\r\n\
        /* c, { } */ StylePtr<Layers<Rgb<1,2,3>>>(),\r\n\
        // line, comment { <\r\n\
        StylePtr<Layers<Black>>(),\r\n\
    \"al\\npha\"\r\n    },\r\n\
    {   \"12-BETA;common\", \"\",\r\n\
        StylePtr<Layers<Red>>(),\r\n\
        StylePtr<Layers<Blue>>(),\r\n\
    \"Beta\"\r\n    },\r\n};\r\n#endif\r\n";

    #[test]
    fn parses_sample() {
        let c = parse_config(SAMPLE).unwrap();
        assert_eq!(c.blades, 2);
        assert_eq!(c.presets.len(), 2);
        assert_eq!(c.presets[0].leaf, "ALPHA");
        assert_eq!(c.presets[0].display, "al\\npha");
        assert_eq!(c.presets[1].leaf, "BETA");
        assert_eq!(c.presets[1].track, "");
        assert!(c.crlf);
        assert!(c.top.ends_with("Preset blade[] = {"));
        assert!(c.bottom.starts_with("};"));
    }

    #[test]
    fn leaf_strip() {
        assert_eq!(leaf_from_folder("10-CHOSEN_HERO"), "CHOSEN_HERO");
        assert_eq!(leaf_from_folder("7-SNIPPETS"), "SNIPPETS");
        assert_eq!(leaf_from_folder("PLAIN"), "PLAIN");
    }
}


#[cfg(test)]
mod case_tests {
    use super::*;

    #[test]
    fn case_insensitive_match_and_caps_output() {
        let cfg = "#ifdef X\nPreset blade[] = {\n { \"1-Maul;common\", \"\", StylePtr<Black>(), \"m\" },\n};\n#endif\n";
        let parsed = parse_config(cfg).unwrap();
        let lib = vec![SoundFont { name: "Pack_MAUL".into(), path: PathBuf::from("/x/Pack/MAUL"), size_bytes: 0, file_count: 0, parent: Some("Pack".into()) }];
        let (store, rep) = apply_import(None, &parsed, &lib, "t.h", false);
        assert_eq!(rep.added, vec!["MAUL".to_string()]);
        assert!(preset_for(&store, &lib, &lib[0]).is_some());
        let out = generate_config(&store, &lib, &["Pack_MAUL".to_string()]).unwrap();
        assert!(out.contains("\"1-MAUL;common\""));
        // re-import with different case overwrites rather than duplicating
        let cfg2 = cfg.replace("Maul", "mAuL");
        let (store2, rep2) = apply_import(Some(store), &parse_config(&cfg2).unwrap(), &lib, "u.h", false);
        assert_eq!(rep2.overwritten.len(), 1);
        assert_eq!(store2.presets.len(), 1);
    }

    #[test]
    fn ambiguous_leaves_use_parent() {
        let mk = |name: &str, path: &str, parent: Option<&str>| SoundFont {
            name: name.into(), path: PathBuf::from(path), size_bytes: 0, file_count: 0, parent: parent.map(String::from),
        };
        let lib = vec![
            mk("Blue_Crossguard", "/l/Blue/Crossguard", Some("Blue")),
            mk("Yellow_Crossguard", "/l/Yellow/Crossguard", Some("Yellow")),
            mk("Pack_MAUL", "/l/Pack/MAUL", Some("Pack")),
        ];
        assert_eq!(export_name(&lib[0], &lib), "BLUE_CROSSGUARD");
        assert_eq!(export_name(&lib[2], &lib), "MAUL");
        let cfg = "#ifdef X\nPreset blade[] = {\n\
            { \"1-Blue_Crossguard;common\", \"\", StylePtr<Red>(), \"b\" },\n\
            { \"2-CROSSGUARD;common\", \"\", StylePtr<Blue>(), \"x\" },\n\
            { \"3-maul;common\", \"\", StylePtr<Green>(), \"m\" },\n};\n#endif\n";
        let (store, rep) = apply_import(None, &parse_config(cfg).unwrap(), &lib, "t.h", false);
        assert_eq!(rep.added, vec!["BLUE_CROSSGUARD".to_string(), "MAUL".to_string()]);
        assert_eq!(rep.unmatched.len(), 1);
        assert!(rep.unmatched[0].1.contains("BLUE_CROSSGUARD or YELLOW_CROSSGUARD"));
        assert!(preset_for(&store, &lib, &lib[0]).is_some());
        assert!(preset_for(&store, &lib, &lib[1]).is_none());
        let fonts: Vec<String> = vec!["Pack_MAUL".into(), "Blue_Crossguard".into()];
        let out = generate_config(&store, &lib, &fonts).unwrap();
        assert!(out.contains("\"1-MAUL;common\"") && out.contains("\"2-BLUE_CROSSGUARD;common\""));
        assert_eq!(missing_for_profile(&store, &lib, &["Yellow_Crossguard".to_string()]).len(), 1);
    }
}

#[cfg(test)]
mod export_tests {
    use super::*;

    #[test]
    fn exported_folders_and_config_agree_for_duplicate_leaves() {
        let root = std::env::temp_dir().join("sfm_dupe_test");
        let _ = std::fs::remove_dir_all(&root);
        let lib_dir = root.join("SoundFonts");
        for d in ["Blue/Crossguard", "Yellow/Crossguard", "Blue/Single", "Pack/MAUL"] {
            let p = lib_dir.join(d);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("config.ini"), "x").unwrap();
        }
        let lib = crate::library::scan_library(&lib_dir).unwrap();
        let cfg = "#ifdef X\nPreset blade[] = {\n\
            { \"1-BLUE_CROSSGUARD;common\", \"\", StylePtr<Red>(), \"a\" },\n\
            { \"2-yellow_crossguard;common\", \"\", StylePtr<Red>(), \"b\" },\n\
            { \"3-SINGLE;common\", \"\", StylePtr<Red>(), \"c\" },\n\
            { \"4-MAUL;common\", \"\", StylePtr<Red>(), \"d\" },\n};\n#endif\n";
        let (store, rep) = apply_import(None, &parse_config(cfg).unwrap(), &lib, "t.h", false);
        assert!(rep.unmatched.is_empty(), "{:?}", rep.unmatched);
        assert_eq!(rep.added.len(), 4);

        // Profile order: Yellow first, then Blue
        let names = vec!["Yellow_Crossguard".to_string(), "Blue_Crossguard".to_string(), "Pack_MAUL".to_string()];
        let out_dir = root.join("profiles");
        crate::library::export_profile_numbered(&lib, &out_dir, "p", &names).unwrap();
        let mut folders: Vec<String> = std::fs::read_dir(out_dir.join("p")).unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        folders.sort();
        assert_eq!(folders, vec!["1-YELLOW_CROSSGUARD", "2-BLUE_CROSSGUARD", "3-MAUL"]);

        let text = generate_config(&store, &lib, &names).unwrap();
        for f in &folders {
            assert!(text.contains(&format!("\"{f};common\"")), "config missing {f}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
