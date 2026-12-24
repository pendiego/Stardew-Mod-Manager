use std::{fs, path::Path};

/// Whether a digit follows any `key` in the line.
fn literal(line: &str, key: &str) -> bool {
    line.split(key).skip(1).any(|value| value.trim_start().starts_with(|c: char| c.is_ascii_digit()))
}

/// Whether every `px` number is on the 4px grid; `1px` is there to convert units.
fn on_grid(line: &str) -> bool {
    line.match_indices("px").all(|(end, _)| {
        let start = line[..end].rfind(|c: char| !c.is_ascii_digit() && c != '.').map_or(0, |i| i + 1);
        let number = &line[start..end];
        number.is_empty() || number == "1" || number.parse::<u32>().is_ok_and(|n| n % 4 == 0)
    })
}

fn raw_color(line: &str) -> bool {
    line.split('#').skip(1).any(|rest| rest.len() >= 6 && rest.bytes().take(6).all(|b| b.is_ascii_hexdigit()))
}

#[test]
fn the_interface_follows_the_design_system() {
    let mut broken = String::new();
    for file in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")).unwrap().flatten() {
        let name = file.file_name().into_string().unwrap();
        if !name.ends_with(".slint") {
            continue;
        }
        for (i, line) in fs::read_to_string(file.path()).unwrap().lines().enumerate() {
            let token = name != "theme.slint";
            for (fails, rule) in [
                (!on_grid(line), "sizes are multiples of 4px"),
                (token && raw_color(line), "colors come from Theme"),
                (token && literal(line, "font-size:"), "font sizes come from Theme"),
                (token && literal(line, "duration:"), "durations come from Motion"),
            ] {
                if fails {
                    broken += &format!("\nui/{name}:{}: {rule}: {}", i + 1, line.trim());
                }
            }
        }
    }
    assert!(broken.is_empty(), "{broken}");
}
