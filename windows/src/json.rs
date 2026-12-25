//! Short ways to walk YouTube Music's deeply nested answers.

use serde_json::Value;

/// Follows a dotted path; a numeric step indexes an array.
pub fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |node, step| match node {
        Value::Array(items) => items.get(step.parse::<usize>().ok()?),
        _ => node.get(step),
    })
}

pub fn text<'a>(value: &'a Value, path: &str) -> Option<&'a str> {
    at(value, path)?.as_str()
}

pub fn list<'a>(value: &'a Value, path: &str) -> &'a [Value] {
    at(value, path).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// The joined text of a `runs` array under `path`.
pub fn runs(value: &Value, path: &str) -> String {
    let Some(node) = at(value, path) else { return String::new() };
    list(node, "runs").iter().filter_map(|run| text(run, "text")).collect()
}

/// The largest picture of a `thumbnails` array.
pub fn picture(value: &Value, path: &str) -> Option<String> {
    list(value, path).last().and_then(|t| text(t, "url")).map(|url| match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_owned(),
    })
}

pub fn not_square(value: &Value, path: &str) -> bool {
    let Some(last) = list(value, path).last() else { return false };
    let size = |key| at(last, key).and_then(Value::as_f64).unwrap_or(0.0);
    let (width, height) = (size("width"), size("height"));
    width > 0.0 && height > 0.0 && !(0.85..=1.15).contains(&(width / height))
}

/// Every object stored under `name`, anywhere below `root`, in document order.
pub fn find_all<'a>(root: &'a Value, name: &str) -> Vec<&'a Value> {
    fn walk<'a>(node: &'a Value, name: &str, out: &mut Vec<&'a Value>) {
        match node {
            Value::Object(map) => {
                if let Some(found) = map.get(name).filter(|v| v.is_object()) {
                    out.push(found);
                }
                map.values().for_each(|v| walk(v, name, out));
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, name, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(root, name, &mut out);
    out
}

pub fn find<'a>(root: &'a Value, name: &str) -> Option<&'a Value> {
    match root {
        Value::Object(map) => map
            .get(name)
            .filter(|v| v.is_object())
            .or_else(|| map.values().find_map(|v| find(v, name))),
        Value::Array(items) => items.iter().find_map(|v| find(v, name)),
        _ => None,
    }
}
