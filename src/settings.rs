//! Reads and adds single settings in the text of rules.ini

fn is_settings_header(line: &str) -> bool {
    line.trim().eq_ignore_ascii_case("[settings]")
}

pub fn get<'a>(ini: &'a str, name: &str) -> Option<&'a str> {
    ini.lines()
        .skip_while(|line| !is_settings_header(line))
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// Returns the same text with the setting added, first in line so that it wins
pub fn with(ini: &str, name: &str, value: &str) -> String {
    let setting = format!("{name} = {value}");
    let mut lines: Vec<&str> = ini.lines().collect();
    match lines.iter().position(|line| is_settings_header(line)) {
        Some(header) => lines.insert(header + 1, &setting),
        None => {
            lines.splice(0..0, ["[Settings]", &setting, ""]);
        }
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_looks_in_the_settings_section() {
        assert_eq!(get("", "Gap"), None);
        assert_eq!(get("[Rules]\nGap = 1\n", "Gap"), None);
        assert_eq!(get("[Settings]\n\n[Rules]\nGap = 1\n", "Gap"), None);
        assert_eq!(get("[settings]\n gap = 4 \n", "Gap"), Some("4"));
    }

    #[test]
    fn adds_a_setting_and_keeps_the_rest_of_the_file() {
        let ini = "; mine\n[Settings]\nGap = 6\n\n[Rules]\nchrome.exe = 1\n";
        let saved = with(ini, "Answer", "yes");
        assert_eq!(get(&saved, "Answer"), Some("yes"));
        for line in ini.lines() {
            assert!(saved.lines().any(|l| l == line), "lost {line:?}");
        }
        assert_eq!(saved.lines().count(), ini.lines().count() + 1);
    }

    #[test]
    fn adds_a_missing_settings_section() {
        let saved = with("[Rules]\nchrome.exe = 1\n", "Answer", "no");
        assert_eq!(get(&saved, "Answer"), Some("no"));
        assert!(saved.contains("[Rules]\nchrome.exe = 1\n"));
        assert_eq!(get(&with("", "Answer", "yes"), "Answer"), Some("yes"));
    }
}
