use super::*;
use once_cell::sync::Lazy;
use regex::Regex;

fn upper(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|ch| ch.to_uppercase().to_string() + chars.as_str())
        .unwrap_or_default()
}
fn identifier(text: &str, style: &str) -> String {
    let mut words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    match style {
        "snake case" => words.join("_"),
        "kebab case" => words.join("-"),
        _ => {
            for w in words.iter_mut().skip(usize::from(style == "camel case")) {
                *w = upper(w)
            }
            words.concat()
        }
    }
}
pub fn developer(input: &str) -> String {
    let text = crate::voice_commands::clean_transcript(input);
    let lower = text.to_lowercase();
    for style in ["pascal case", "camel case", "snake case", "kebab case"] {
        if let Some(rest) = lower.strip_prefix(&format!("{style} ")) {
            return identifier(rest, style);
        }
    }
    match lower.as_str() {
        "open curly bracket" | "open curly brace" => return "{".into(),
        "close curly bracket" | "close curly brace" => return "}".into(),
        _ => {}
    }
    if let Some(rest) = lower.strip_prefix("console log ") {
        return format!("console.log({});", identifier(rest, "camel case"));
    }
    if let Some(rest) = lower.strip_prefix("git commit message ") {
        return if let Some(fix) = rest.strip_prefix("fixed ") {
            format!("fix: {fix}")
        } else {
            format!("feat: {rest}")
        };
    }
    if let Some((left, right)) = lower.split_once(" dot ") {
        return format!(
            "{}.{}()",
            identifier(left, "camel case"),
            identifier(right.trim_end_matches(" parentheses"), "pascal case")
        );
    }
    input.to_owned()
}

static SYMBOL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b(?:class|interface|enum|struct|trait|type|fn|function|record|def)\s+([A-Za-z_][A-Za-z0-9_]{2,70})").expect("symbol regex")
});
pub fn symbols(root: &str) -> Result<Vec<String>, String> {
    let root = PathBuf::from(root);
    if !root.is_absolute() || !root.is_dir() {
        return Err("folder".into());
    }
    let mut queue = vec![root];
    let mut names = std::collections::BTreeSet::new();
    let mut budget: u64 = 20_000_000;
    let mut entries = 0;
    while let Some(dir) = queue.pop() {
        for entry in fs::read_dir(dir).map_err(err)?.flatten() {
            entries += 1;
            if entries > 10000 || budget == 0 || names.len() >= 500 {
                return Ok(names.into_iter().take(500).collect());
            }
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.')
                || matches!(
                    name.as_ref(),
                    "vendor" | "node_modules" | "bin" | "obj" | "target" | "dist" | "build"
                )
            {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                queue.push(path);
                continue;
            }
            if !kind.is_file()
                || !matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some("cs" | "ts" | "tsx" | "js" | "rs" | "py" | "dart" | "go" | "java")
                )
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.len() > 256000 {
                continue;
            }
            budget = budget.saturating_sub(meta.len());
            if let Ok(code) = fs::read_to_string(path) {
                names.extend(SYMBOL.captures_iter(&code).map(|c| c[1].to_owned()));
            }
        }
    }
    Ok(names.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn symbols_exclude_dependencies() {
        let root = std::env::temp_dir().join(format!("saylo-{}", new_id()));
        let vendor = root.join("node_modules");
        fs::create_dir_all(&vendor).unwrap();
        fs::write(root.join("a.ts"), "class MyRepo {} interface MyRepo {}").unwrap();
        fs::write(vendor.join("b.ts"), "class OtherRepo {}").unwrap();
        assert_eq!(symbols(root.to_str().unwrap()).unwrap(), vec!["MyRepo"]);
        fs::remove_file(root.join("a.ts")).unwrap();
        fs::remove_file(vendor.join("b.ts")).unwrap();
        fs::remove_dir(vendor).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn dev_examples() {
        for (spoken, expected) in [
            ("Camel case first name.", "firstName"),
            ("pascal case user repository", "UserRepository"),
            ("Snake case created at", "created_at"),
            (
                "user service dot get user async",
                "userService.GetUserAsync()",
            ),
            ("console log user", "console.log(user);"),
            ("Git commit message fixed login bug", "fix: login bug"),
            ("normal sentence.", "normal sentence."),
        ] {
            assert_eq!(developer(spoken), expected)
        }
    }
}
