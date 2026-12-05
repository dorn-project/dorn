//! Unified-diff patch validation (rejects empty patches, non-diff files, and path escapes).

/// Validate that `bytes` is a safe unified diff whose target paths stay within the source root,
/// and normalize `-p0` file headers (`--- path` / `+++ path`) to `-p1` (`--- a/path` / `+++ b/path`).
pub fn normalize_unified_patch(bytes: &[u8]) -> Result<Vec<u8>, String> {
    validate_unified_patch(bytes)?;
    let text = std::str::from_utf8(bytes).map_err(|_| "patch is not valid UTF-8".to_owned())?;

    // Check if every non-/dev/null header already uses standard -p1 (`a/` or `b/`) prefixes.
    let mut needs_p1 = false;
    for line in text.lines() {
        if let Some(rest) = line
            .strip_prefix("--- ")
            .or_else(|| line.strip_prefix("+++ "))
        {
            let raw_path = rest.split('\t').next().unwrap_or("").trim();
            if raw_path != "/dev/null" && !raw_path.starts_with("a/") && !raw_path.starts_with("b/")
            {
                needs_p1 = true;
                break;
            }
        }
    }
    if !needs_p1 {
        return Ok(bytes.to_vec());
    }

    let mut out = String::with_capacity(text.len() + 64);
    for line in text.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("--- ") {
            let raw_path = rest.split('\t').next().unwrap_or("").trim();
            if raw_path != "/dev/null" && !raw_path.starts_with("a/") {
                out.push_str("--- a/");
                out.push_str(rest);
                continue;
            }
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            let raw_path = rest.split('\t').next().unwrap_or("").trim();
            if raw_path != "/dev/null" && !raw_path.starts_with("b/") {
                out.push_str("+++ b/");
                out.push_str(rest);
                continue;
            }
        }
        out.push_str(line);
    }
    Ok(out.into_bytes())
}

/// Validate that `bytes` is a safe unified diff whose target paths stay within the source root.
pub fn validate_unified_patch(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("empty patch file".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "patch is not valid UTF-8".to_owned())?;
    let mut has_hunk = false;
    let mut has_header = false;
    for line in text.lines() {
        if line.starts_with("--- ") || line.starts_with("+++ ") {
            has_header = true;
            let raw_path = line[4..].split('\t').next().unwrap_or("").trim();
            if raw_path == "/dev/null" {
                continue;
            }
            let stripped = raw_path
                .strip_prefix("a/")
                .or_else(|| raw_path.strip_prefix("b/"))
                .unwrap_or(raw_path);
            if stripped.is_empty()
                || stripped.starts_with('/')
                || stripped.contains('\\')
                || stripped.split('/').any(|seg| seg == "..")
            {
                return Err(format!("unsafe patch path: {raw_path:?}"));
            }
        } else if line.starts_with("@@ ") && line.contains(" @@") {
            has_hunk = true;
        }
    }
    if !has_header || !has_hunk {
        return Err("file is not a unified diff patch".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_unified_diff() {
        let patch = b"--- a/CMakeLists.txt\n+++ b/CMakeLists.txt\n@@ -1,1 +1,1 @@\n-old\n+new\n";
        validate_unified_patch(patch).unwrap();
    }

    #[test]
    fn normalizes_p0_headers_to_p1() {
        let p0 = b"--- configure\n+++ configure\n@@ -1,1 +1,1 @@\n-old\n+new\n";
        let norm = normalize_unified_patch(p0).unwrap();
        let text = std::str::from_utf8(&norm).unwrap();
        assert!(text.starts_with("--- a/configure\n+++ b/configure\n"));
        // Already -p1 patch is returned unchanged
        let p1 = b"--- a/CMakeLists.txt\n+++ b/CMakeLists.txt\n@@ -1,1 +1,1 @@\n-old\n+new\n";
        assert_eq!(normalize_unified_patch(p1).unwrap(), p1);
    }

    #[test]
    fn rejects_path_escape_and_non_diff() {
        let escape = b"--- a/../evil.txt\n+++ b/../evil.txt\n@@ -1,1 +1,1 @@\n-a\n+b\n";
        assert!(validate_unified_patch(escape).is_err());
        assert!(validate_unified_patch(b"not a patch").is_err());
    }
}
