use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::BridgeError;

const MAX_REMOTE_PATH_BYTES: usize = 4096;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct RemotePath(String);

impl RemotePath {
    pub fn new(value: impl Into<String>) -> Result<Self, BridgeError> {
        let raw = value.into();
        if !raw_path_is_acceptable(&raw) {
            return Err(BridgeError::invalid_input("file.path.invalid"));
        }
        let normalized = collapse_absolute_path(&raw)?;
        Ok(Self(normalized))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn parent(&self) -> Self {
        if self.0.len() <= 1 {
            return Self(String::from("/"));
        }
        let cut = self
            .0
            .rfind('/')
            .expect("normalized remote paths always contain a slash");
        if cut == 0 {
            Self(String::from("/"))
        } else {
            Self(self.0[..cut].to_owned())
        }
    }

    pub fn join_component(&self, component: &str) -> Result<Self, BridgeError> {
        if component_is_unsafe(component) {
            return Err(BridgeError::invalid_input("file.path.component_invalid"));
        }
        let mut joined = String::with_capacity(self.0.len() + component.len() + 1);
        let base = self.0.trim_end_matches('/');
        joined.push_str(base);
        joined.push('/');
        joined.push_str(component);
        Self::new(joined)
    }

    #[must_use]
    pub fn file_name(&self) -> &str {
        match self.0.rfind('/') {
            Some(index) => &self.0[index + 1..],
            None => "",
        }
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RemotePath {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::new(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

fn raw_path_is_acceptable(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > MAX_REMOTE_PATH_BYTES {
        return false;
    }
    if !raw.starts_with('/') {
        return false;
    }
    raw.chars().all(|ch| !ch.is_control())
}

fn component_is_unsafe(component: &str) -> bool {
    component.is_empty()
        || component == "."
        || component == ".."
        || component.as_bytes().contains(&b'/')
}

fn collapse_absolute_path(raw: &str) -> Result<String, BridgeError> {
    let mut stack: Vec<&str> = Vec::new();
    let mut cursor = 1;
    let bytes = raw.as_bytes();
    loop {
        let rest = &raw[cursor..];
        let slash = rest.find('/');
        let end = slash.map_or(raw.len(), |offset| cursor + offset);
        let segment = &raw[cursor..end];
        apply_segment(&mut stack, segment)?;
        match slash {
            Some(_) => cursor = end + 1,
            None => break,
        }
        if cursor > bytes.len() {
            break;
        }
    }
    Ok(render_stack(&stack))
}

fn apply_segment<'a>(stack: &mut Vec<&'a str>, segment: &'a str) -> Result<(), BridgeError> {
    match segment {
        "" | "." => Ok(()),
        ".." => {
            if stack.pop().is_none() {
                Err(BridgeError::invalid_input("file.path.escapes_root"))
            } else {
                Ok(())
            }
        }
        name => {
            stack.push(name);
            Ok(())
        }
    }
}

fn render_stack(stack: &[&str]) -> String {
    if stack.is_empty() {
        return String::from("/");
    }
    let mut out = String::new();
    for part in stack {
        out.push('/');
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapses_dot_segments_and_double_slashes() {
        let path = RemotePath::new("/sdcard//Download/./keep/../app.apk").expect("valid");
        assert_eq!(path.as_str(), "/sdcard/Download/app.apk");
        assert_eq!(path.file_name(), "app.apk");
        assert_eq!(path.parent().as_str(), "/sdcard/Download");
    }

    #[test]
    fn trailing_slash_is_stripped_except_root() {
        assert_eq!(
            RemotePath::new("/sdcard/").expect("valid").as_str(),
            "/sdcard"
        );
        assert_eq!(RemotePath::new("/").expect("root").file_name(), "");
    }

    #[test]
    fn rejects_oversize_nul_and_other_controls() {
        let long = format!("/{}", "a".repeat(MAX_REMOTE_PATH_BYTES));
        assert!(RemotePath::new(long).is_err());
        assert!(RemotePath::new("/has\0nul").is_err());
        assert!(RemotePath::new("/tab\there").is_err());
        let err = RemotePath::new("/../up").expect_err("escape");
        assert_eq!(err.message_key, "file.path.escapes_root");
    }

    #[test]
    fn join_rejects_dots_and_slashes() {
        let root = RemotePath::new("/").expect("root");
        assert_eq!(root.join_component("data").expect("join").as_str(), "/data");
        assert!(root.join_component("").is_err());
        assert!(root.join_component(".").is_err());
        assert!(root.join_component("..").is_err());
        assert!(root.join_component("a/b").is_err());
        let err = root.join_component("").expect_err("empty component");
        assert_eq!(err.message_key, "file.path.component_invalid");
    }
}
