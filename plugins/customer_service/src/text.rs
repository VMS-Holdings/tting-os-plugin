use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// One section of the plugin's locale files, for text the process writes itself (Slack messages, task titles, notices).
/// Only `{name}` placeholders are used in these keys, so no ICU parsing is needed here.
#[derive(Clone, Default)]
pub struct Texts {
    langs: HashMap<String, Value>,
}

impl Texts {
    pub fn load(dir: &Path, section: &str) -> Self {
        let mut langs = HashMap::new();
        for l in crate::LANGS {
            if let Ok(s) = std::fs::read_to_string(dir.join("locales").join(format!("{l}.json")))
                && let Ok(v) = serde_json::from_str::<Value>(&s)
            {
                langs.insert(l.to_string(), v[section].clone());
            }
        }
        Texts { langs }
    }

    fn raw(&self, lang: &str, key: &str) -> Option<String> {
        let pointer = format!("/{}", key.replace('.', "/"));
        self.langs
            .get(lang)
            .and_then(|m| m.pointer(&pointer))
            .and_then(Value::as_str)
            .map(String::from)
    }

    pub fn t(&self, lang: &str, key: &str, vars: &[(&str, String)]) -> String {
        let mut s = self
            .raw(lang, key)
            .or_else(|| self.raw("en", key))
            .unwrap_or_else(|| key.to_string());
        for (k, v) in vars {
            s = s.replace(&format!("{{{k}}}"), v);
        }
        s
    }
}
