//! Deterministic Rust-style target conditions. Evaluation uses only the supplied target.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{Arch, Env, Error, Os, Target};

type Values = &'static [(&'static str, fn(&Target) -> bool)];

const TARGET_KEYS: &[(&str, Values)] = &[
    (
        "target_arch",
        &[
            ("x86_64", |t| t.arch == Arch::X86_64),
            ("aarch64", |t| t.arch == Arch::Aarch64),
        ],
    ),
    (
        "target_os",
        &[
            ("linux", |t| t.os == Os::Linux),
            ("windows", |t| t.os == Os::Windows),
            ("macos", |t| t.os == Os::Macos),
        ],
    ),
    (
        "target_env",
        &[
            ("gnu", |t| t.env == Env::Gnu),
            ("musl", |t| t.env == Env::Musl),
            ("msvc", |t| t.env == Env::Msvc),
            ("mingw", |t| t.env == Env::Mingw),
            ("", |t| t.env == Env::None),
        ],
    ),
    (
        "target_family",
        &[
            ("unix", |t| matches!(t.os, Os::Linux | Os::Macos)),
            ("windows", |t| t.os == Os::Windows),
        ],
    ),
];

/// A validated target condition, parsed from a wrapped cfg expression.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CfgExpr(Expr);

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Expr {
    All(Vec<Expr>),
    Any(Vec<Expr>),
    Not(Box<Expr>),
    Predicate {
        key: &'static str,
        value: &'static str,
    },
}

impl CfgExpr {
    pub fn eval(&self, target: &Target) -> bool {
        self.0.eval(target)
    }

    /// Match any supplied target to the precision of the condition language.
    pub fn for_targets(targets: &[Target]) -> Self {
        Self(Expr::Any(
            targets
                .iter()
                .map(|target| {
                    Expr::All(
                        TARGET_KEYS
                            .iter()
                            .filter(|(key, _)| *key != "target_family")
                            .map(|(key, values)| {
                                if let Some((value, _)) =
                                    values.iter().find(|(_, matches)| matches(target))
                                {
                                    Expr::Predicate { key, value }
                                } else {
                                    Expr::Not(Box::new(Expr::Any(
                                        values
                                            .iter()
                                            .map(|(value, _)| Expr::Predicate { key, value })
                                            .collect(),
                                    )))
                                }
                            })
                            .collect(),
                    )
                })
                .collect(),
        ))
    }
}

impl Expr {
    fn eval(&self, target: &Target) -> bool {
        match self {
            Self::All(exprs) => exprs.iter().all(|expr| expr.eval(target)),
            Self::Any(exprs) => exprs.iter().any(|expr| expr.eval(target)),
            Self::Not(expr) => !expr.eval(target),
            Self::Predicate { key, value } => TARGET_KEYS
                .iter()
                .find(|(name, _)| name == key)
                .and_then(|(_, values)| values.iter().find(|(name, _)| name == value))
                .is_some_and(|(_, compare)| compare(target)),
        }
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::All(exprs) | Self::Any(exprs) => {
                f.write_str(if matches!(self, Self::All(_)) {
                    "all("
                } else {
                    "any("
                })?;
                for (index, expr) in exprs.iter().enumerate() {
                    if index != 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{expr}")?;
                }
                f.write_str(")")
            }
            Self::Not(expr) => write!(f, "not({expr})"),
            Self::Predicate { key, value } => write!(f, "{key} = \"{value}\""),
        }
    }
}

impl fmt::Display for CfgExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cfg({})", self.0)
    }
}

impl FromStr for CfgExpr {
    type Err = Error;

    fn from_str(input: &str) -> Result<Self, Error> {
        let mut parser = Parser {
            len: input.len(),
            rest: input,
        };
        if parser.ident() != "cfg" || !parser.take("(") {
            return Err(parser.error("expected cfg(...)"));
        }
        let expr = parser.expr(0)?;
        parser.close()?;
        if !parser.rest.trim().is_empty() {
            return Err(parser.error("unexpected trailing input"));
        }
        Ok(Self(expr))
    }
}

impl TryFrom<String> for CfgExpr {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Error> {
        value.parse()
    }
}

impl From<CfgExpr> for String {
    fn from(condition: CfgExpr) -> Self {
        condition.to_string()
    }
}

struct Parser<'a> {
    len: usize,
    rest: &'a str,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &'static str) -> Error {
        Error::Cfg {
            offset: self.len - self.rest.trim_start().len(),
            message,
        }
    }

    fn take(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(rest) = self.rest.strip_prefix(token) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn ident(&mut self) -> &'a str {
        self.rest = self.rest.trim_start();
        let end = self
            .rest
            .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
            .unwrap_or(self.rest.len());
        let (ident, rest) = self.rest.split_at(end);
        self.rest = rest;
        ident
    }

    fn quoted(&mut self) -> Result<&'a str, Error> {
        if !self.take("\"") {
            return Err(self.error("expected a quoted value"));
        }
        let (value, rest) = self
            .rest
            .split_once('"')
            .ok_or_else(|| self.error("unterminated quoted value"))?;
        self.rest = rest;
        Ok(value)
    }

    fn close(&mut self) -> Result<(), Error> {
        if self.take(")") {
            Ok(())
        } else {
            Err(self.error("expected ')'"))
        }
    }

    fn expr(&mut self, depth: usize) -> Result<Expr, Error> {
        if depth >= 128 {
            return Err(self.error("condition exceeds the maximum nesting depth"));
        }
        let name = self.ident();
        if matches!(name, "all" | "any" | "not") && self.take("(") {
            if name == "not" {
                let expr = self.expr(depth + 1)?;
                self.close()?;
                return Ok(Expr::Not(Box::new(expr)));
            }
            let mut exprs = Vec::new();
            while !self.take(")") {
                exprs.push(self.expr(depth + 1)?);
                if !self.take(",") {
                    self.close()?;
                    break;
                }
            }
            return Ok(if name == "all" {
                Expr::All(exprs)
            } else {
                Expr::Any(exprs)
            });
        }

        let (key, value) = if self.take("=") {
            (name, self.quoted()?)
        } else if matches!(name, "unix" | "windows") {
            ("target_family", name)
        } else {
            return Err(self.error("expected a target predicate"));
        };
        let &(key, values) = TARGET_KEYS
            .iter()
            .find(|(name, _)| *name == key)
            .ok_or_else(|| self.error("unknown target key"))?;
        let &(value, _) = values
            .iter()
            .find(|(name, _)| *name == value)
            .ok_or_else(|| self.error("unknown value for target key"))?;
        Ok(Expr::Predicate { key, value })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_all_tier_targets_without_host_state() {
        let conditions = [
            r#"cfg(target_arch = "x86_64")"#,
            r#"cfg(target_arch = "aarch64")"#,
            r#"cfg(all(target_os = "linux", target_env = "gnu", unix))"#,
            r#"cfg(all(windows, target_env = "msvc"))"#,
            r#"cfg(all(target_os = "macos", target_env = "", unix))"#,
        ]
        .map(|condition| condition.parse::<CfgExpr>().unwrap());
        for (arch, arch_index) in [("x86_64", 0), ("aarch64", 1)] {
            for (platform, platform_index) in [("linux-gnu", 2), ("windows-msvc", 3), ("macos", 4)]
            {
                let target = format!("{arch}-{platform}").parse().unwrap();
                for (index, condition) in conditions.iter().enumerate() {
                    assert_eq!(
                        condition.eval(&target),
                        index == arch_index || index == platform_index,
                        "{condition} vs {target}"
                    );
                }
            }
        }
        for (platform, env) in [("linux-musl", "musl"), ("windows-mingw", "mingw")] {
            let target = format!("x86_64-{platform}").parse().unwrap();
            assert!(
                format!("cfg(target_env = \"{env}\")")
                    .parse::<CfgExpr>()
                    .unwrap()
                    .eval(&target)
            );
        }
        let unknown = Target {
            arch: Arch::Other("x86_64".into()),
            os: Os::Other("linux".into()),
            env: Env::Other("gnu".into()),
        };
        assert!(conditions.iter().all(|condition| !condition.eval(&unknown)));
        assert!(!"cfg(unix)".parse::<CfgExpr>().unwrap().eval(&unknown));
        assert!("cfg(all())".parse::<CfgExpr>().unwrap().eval(&unknown));
        assert!(!"cfg(any())".parse::<CfgExpr>().unwrap().eval(&unknown));
    }

    #[test]
    fn normalizes_whitespace_aliases_and_trailing_commas() {
        let condition: CfgExpr =
            r#" cfg ( all (target_os="windows" , not ( target_env = "gnu" ) , ) ) "#
                .parse()
                .unwrap();
        assert_eq!(
            condition.to_string(),
            r#"cfg(all(target_os = "windows", not(target_env = "gnu")))"#
        );
        assert_eq!(condition.to_string().parse::<CfgExpr>().unwrap(), condition);
        let family: CfgExpr = r#"cfg(target_family = "windows")"#.parse().unwrap();
        assert_eq!("cfg(windows)".parse::<CfgExpr>().unwrap(), family);
        assert!(condition.eval(&"x86_64-windows-msvc".parse().unwrap()));
        assert!(!condition.eval(&"x86_64-windows-gnu".parse().unwrap()));
        assert!(
            "cfg(any(unix, windows))"
                .parse::<CfgExpr>()
                .unwrap()
                .eval(&"aarch64-macos".parse().unwrap())
        );
    }

    #[test]
    fn rejects_invalid_expressions() {
        for input in [
            "",
            "windows",
            "cfg()",
            "cfg(unknown)",
            r#"cfg(target_vendor = "apple")"#,
            r#"cfg(target_os = "macOS")"#,
            "cfg(target_os = windows)",
            "cfg(target_os = \"windows)",
            "cfg(windows) trailing",
            "cfg(all(windows)",
            "cfg(all(,))",
            "cfg(all(windows unix))",
            "cfg(not())",
            "cfg(not(windows, unix))",
            "cfg(not(unix,))",
        ] {
            assert!(input.parse::<CfgExpr>().is_err(), "{input}");
        }
        let deep = format!("cfg({}unix{})", "not(".repeat(128), ")".repeat(128));
        assert!(deep.parse::<CfgExpr>().is_err());
    }
}
