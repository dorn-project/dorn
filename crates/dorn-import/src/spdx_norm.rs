//! Deterministic SPDX license normalization. Every output is validated with `spdx::Expression::parse`.

use std::collections::BTreeSet;

pub(crate) fn allowed(expression: &spdx::Expression, policy: &BTreeSet<&str>) -> bool {
    expression.evaluate(|req| match req.license {
        spdx::LicenseItem::Spdx { id, or_later } if id.is_gnu() => {
            let name = id
                .name
                .trim_end_matches("-only")
                .trim_end_matches("-or-later");
            let suffix = if or_later { "-or-later" } else { "-only" };
            policy.contains(format!("{name}{suffix}").as_str())
        }
        spdx::LicenseItem::Spdx {
            id,
            or_later: false,
        } => policy.contains(id.name),
        _ => false,
    })
}

/// Normalize a raw upstream license string (from Conan, vcpkg, Xmake, Spack, WrapDB)
/// into a validated SPDX expression, or return `None` if unknown/ambiguous.
pub fn normalize_license(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches(|c| matches!(c, '"' | '\''));
    if trimmed.is_empty() {
        return None;
    }

    // Fast path: already a valid SPDX expression.
    if spdx::Expression::parse(trimmed).is_ok() {
        return Some(trimmed.to_owned());
    }

    // Handle common alias table before trying composite splitting.
    if let Some(mapped) = single_alias(trimmed) {
        return validate(mapped);
    }

    // Handle comma- or slash-separated compound licenses common in Conan/Xmake
    // e.g. "MIT, Apache-2.0" or "BSD-3-Clause / MIT" or "LGPL-2.1 or MIT"
    let normalized = trimmed
        .replace(" OR ", " | ")
        .replace(" or ", " | ")
        .replace(" AND ", " & ")
        .replace(" and ", " & ");
    if normalized.contains(" | ") || normalized.contains(" & ") {
        let sep = if normalized.contains(" | ") && !normalized.contains(" & ") {
            (" | ", " OR ")
        } else if normalized.contains(" & ") && !normalized.contains(" | ") {
            (" & ", " AND ")
        } else {
            return None;
        };
        let parts: Option<Vec<String>> = normalized
            .split(sep.0)
            .map(|p| normalize_single(p.trim()))
            .collect();
        if let Some(parts) = parts {
            if !parts.is_empty() {
                let expr = parts.join(sep.1);
                return validate(&expr);
            }
        }
    }

    None
}

fn normalize_single(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c| matches!(c, '(' | ')' | '"' | '\''));
    if trimmed.is_empty() {
        return None;
    }
    if spdx::Expression::parse(trimmed).is_ok() {
        return Some(trimmed.to_owned());
    }
    single_alias(trimmed).and_then(validate)
}

fn validate(expr: &str) -> Option<String> {
    spdx::Expression::parse(expr).ok().map(|_| expr.to_owned())
}

fn single_alias(raw: &str) -> Option<&'static str> {
    match raw.to_ascii_lowercase().as_str() {
        "mit" | "mit license" | "expat" => Some("MIT"),
        "apache-2.0" | "apache 2.0" | "apache2" | "apache-2" | "apache license 2.0" | "asl 2.0" => {
            Some("Apache-2.0")
        }
        "apache-2.0 with llvm-exception" | "apache-2.0 with llvm exception" => {
            Some("Apache-2.0 WITH LLVM-exception")
        }
        "bsd-2-clause" | "bsd 2-clause" | "bsd-2" | "bsd2" => Some("BSD-2-Clause"),
        "bsd-3-clause" | "bsd 3-clause" | "bsd-3" | "bsd3" | "new bsd" | "modified bsd" => {
            Some("BSD-3-Clause")
        }
        "bsd-4-clause" | "bsd 4-clause" => Some("BSD-4-Clause"),
        "0bsd" | "bsd-0-clause" => Some("0BSD"),
        "zlib" | "zlib/libpng" | "zlib-acknowledgement" => Some("Zlib"),
        "bsl-1.0" | "boost" | "boost-1.0" | "boost software license 1.0" => Some("BSL-1.0"),
        "isc" => Some("ISC"),
        "unlicense" | "the unlicense" => Some("Unlicense"),
        "cc0-1.0" | "cc0" => Some("CC0-1.0"),
        "wtfpl" => Some("WTFPL"),
        "mpl-2.0" | "mpl 2.0" => Some("MPL-2.0"),
        "mpl-1.1" => Some("MPL-1.1"),
        "lgpl-2.0" | "lgpl-2.0-only" => Some("LGPL-2.0-only"),
        "lgpl-2.0+" | "lgpl-2.0-or-later" => Some("LGPL-2.0-or-later"),
        "lgpl-2.1" | "lgpl-2.1-only" => Some("LGPL-2.1-only"),
        "lgpl-2.1+" | "lgpl-2.1-or-later" => Some("LGPL-2.1-or-later"),
        "lgpl-3.0" | "lgpl-3.0-only" => Some("LGPL-3.0-only"),
        "lgpl-3.0+" | "lgpl-3.0-or-later" => Some("LGPL-3.0-or-later"),
        "gpl-2.0" | "gpl-2.0-only" => Some("GPL-2.0-only"),
        "gpl-2+" | "gplv2+" | "gpl-2.0+" | "gpl-2.0-or-later" => Some("GPL-2.0-or-later"),
        "gpl-3.0" | "gpl-3.0-only" => Some("GPL-3.0-only"),
        "gpl-3+" | "gplv3+" | "gpl-3.0+" | "gpl-3.0-or-later" => Some("GPL-3.0-or-later"),
        "agpl-3.0" | "agpl-3.0-only" => Some("AGPL-3.0-only"),
        "agpl-3.0+" | "agpl-3.0-or-later" => Some("AGPL-3.0-or-later"),
        "openssl" => Some("OpenSSL"),
        "bzip2-1.0.6" | "bzip2" => Some("bzip2-1.0.6"),
        "curl" => Some("curl"),
        "libpng" | "libpng-2.0" => Some("Libpng"),
        "libtiff" => Some("libtiff"),
        "postgresql" => Some("PostgreSQL"),
        "ftl" | "freetype" => Some("FTL"),
        "ncsa" | "uiuc" => Some("NCSA"),
        "ijg" => Some("IJG"),
        "blessing" | "sqlite" => Some("blessing"),
        "x11" => Some("X11"),
        "epl-1.0" => Some("EPL-1.0"),
        "epl-2.0" => Some("EPL-2.0"),
        "cddl-1.0" => Some("CDDL-1.0"),
        "artistic-2.0" => Some("Artistic-2.0"),
        "unicode-dfs-2016" | "unicode-3.0" => Some("Unicode-3.0"),
        "icu" => Some("ICU"),
        "mit-0" | "mit no attribution" => Some("MIT-0"),
        "npl-1.1" => Some("NPL-1.1"),
        "sgi-b-2.0" => Some("SGI-B-2.0"),
        "afl-2.1" => Some("AFL-2.1"),
        "afl-3.0" => Some("AFL-3.0"),
        "ms-pl" => Some("MS-PL"),
        "ms-rl" => Some("MS-RL"),
        "ofl-1.1" => Some("OFL-1.1"),
        "eupl-1.2" => Some("EUPL-1.2"),
        "cecill-2.1" => Some("CECILL-2.1"),
        "cpal-1.0" => Some("CPAL-1.0"),
        "lppl-1.3c" => Some("LPPL-1.3c"),
        "psl-1.0" => Some("Python-2.0"),
        "gfdl-1.3" => Some("GFDL-1.3-only"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_common_expressions() {
        assert_eq!(normalize_license("MIT").as_deref(), Some("MIT"));
        assert_eq!(normalize_license("Zlib").as_deref(), Some("Zlib"));
        assert_eq!(
            normalize_license("Apache 2.0").as_deref(),
            Some("Apache-2.0")
        );
        assert_eq!(
            normalize_license("MIT OR Apache-2.0").as_deref(),
            Some("MIT OR Apache-2.0")
        );
        assert_eq!(normalize_license("BSL-1.0").as_deref(), Some("BSL-1.0"));
        assert_eq!(
            normalize_license("LGPL-2.1+").as_deref(),
            Some("LGPL-2.1-or-later")
        );
        assert_eq!(normalize_license("proprietary-custom-blah"), None);
        assert_eq!(normalize_license(""), None);
    }
}
