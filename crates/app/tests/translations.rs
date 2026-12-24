use std::{collections::HashMap, fs, path::Path};

/// Reads a quoted string with `\` escapes at the start of `s`; returns it raw and what follows.
fn quoted(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start().strip_prefix('"')?;
    let mut escaped = false;
    let end = s.find(|c| {
        let ends = c == '"' && !escaped;
        escaped = c == '\\' && !escaped;
        ends
    })?;
    Some((&s[..end], &s[end + 1..]))
}

/// Context and text of every `@tr`.
fn sources() -> Vec<(String, String)> {
    let mut found = Vec::new();
    for file in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")).unwrap().flatten() {
        if file.path().extension().is_none_or(|e| e != "slint") {
            continue;
        }
        let text = fs::read_to_string(file.path()).unwrap();
        for call in text.split("@tr(").skip(1) {
            let (first, rest) = quoted(call).expect("@tr takes a literal");
            found.push(match rest.trim_start().strip_prefix("=>") {
                Some(rest) => (first.to_owned(), quoted(rest).unwrap().0.to_owned()),
                None => (String::new(), first.to_owned()),
            });
        }
    }
    found
}

fn portuguese() -> HashMap<(String, String), String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("lang/pt/LC_MESSAGES/stardew-mod-manager.po");
    let (mut context, mut id, mut found) = (String::new(), String::new(), HashMap::new());
    for line in fs::read_to_string(path).unwrap().lines() {
        let value = |key: &str| line.strip_prefix(key).and_then(quoted).map(|(text, _)| text.to_owned());
        if let Some(text) = value("msgctxt ") {
            context = text;
        } else if let Some(text) = value("msgid ") {
            id = text;
        } else if let Some(text) = value("msgstr ") {
            let key = (std::mem::take(&mut context), std::mem::take(&mut id));
            assert!(found.insert(key.clone(), text).is_none(), "{key:?} is there twice");
        }
    }
    found
}

#[test]
fn every_text_has_a_portuguese_version() {
    let portuguese = portuguese();
    let sources = sources();
    assert!(sources.len() > 100);
    for source in &sources {
        let text = portuguese.get(source).map_or("", |t| t);
        assert!(!text.is_empty(), "{source:?} is not translated");
        assert_eq!(text.matches("{}").count(), source.1.matches("{}").count(), "placeholders of {source:?}");
    }
    for key in portuguese.keys().filter(|k| !k.1.is_empty()) {
        assert!(sources.contains(key), "{key:?} is no longer used");
    }
}

#[test]
fn every_error_code_has_a_text() {
    let text = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/text.slint")).unwrap();
    for code in [
        "game_not_found",
        "not_a_game_dir",
        "game_too_old",
        "smapi_missing",
        "game_running",
        "network",
        "http",
        "bad_archive",
        "unsafe_archive",
        "unsupported_archive",
        "no_manifest",
        "xnb_mod",
        "checksum",
        "folder_exists",
        "nexus_unavailable",
        "downloads_dir_missing",
        "steam_running",
        "steam_game",
        "steam_config",
        "app_update",
        "io",
    ] {
        assert!(text.contains(&format!("if code == \"{code}\" {{ return @tr(")), "{code}");
    }
}
