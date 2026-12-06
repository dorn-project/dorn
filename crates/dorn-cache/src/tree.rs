use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{self, Metadata},
    path::{Path, PathBuf},
};

use crate::{ArtifactFile, ArtifactManifest, ArtifactSymlink, Error, validate_path};

#[derive(Default)]
pub(crate) struct CapturedTree {
    pub files: Vec<(String, Metadata)>,
    pub symlinks: Vec<ArtifactSymlink>,
    pub directories: Vec<String>,
}

impl CapturedTree {
    pub(crate) fn read(root: &Path) -> Result<Self, Error> {
        if !fs::symlink_metadata(root)?.is_dir() {
            return Err(Error::ArtifactPath(root.into()));
        }
        let mut tree = Self::default();
        let mut dirs = vec![String::new()];
        while let Some(dir) = dirs.pop() {
            let mut entries = fs::read_dir(root.join(&dir))?.peekable();
            if entries.peek().is_none() && !dir.is_empty() {
                tree.directories.push(dir);
                continue;
            }
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| Error::ArtifactPath(path.clone()))?;
                let relative = if dir.is_empty() {
                    name.into()
                } else {
                    format!("{dir}/{name}")
                };
                let metadata = fs::symlink_metadata(&path)?;
                if metadata.is_symlink() {
                    let target = fs::read_link(&path)?;
                    let target = target
                        .to_str()
                        .ok_or_else(|| link_error(&relative, "target is not UTF-8"))?;
                    tree.symlinks.push(ArtifactSymlink {
                        path: relative,
                        target: if cfg!(windows) {
                            target.replace('\\', "/")
                        } else {
                            target.into()
                        },
                    });
                    continue;
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        return Err(Error::ArtifactPath(path));
                    }
                }
                if metadata.is_dir() {
                    dirs.push(relative);
                } else if metadata.is_file() {
                    tree.files.push((relative, metadata));
                } else {
                    return Err(Error::ArtifactPath(path));
                }
            }
        }
        Ok(tree)
    }

    pub(crate) fn validate(&self) -> Result<(), Error> {
        self.tree()?;
        Ok(())
    }

    pub(crate) fn tree(&self) -> Result<Tree<'_>, Error> {
        Tree::new(
            self.files.iter().map(|(path, _)| path.as_str()),
            &self.symlinks,
            &self.directories,
        )
    }
}

pub fn validate_outputs(root: &Path) -> Result<(), Error> {
    let tree = CapturedTree::read(root)?;
    if !tree.symlinks.is_empty() {
        tree.validate()?;
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Node<'a> {
    File,
    Directory,
    Link(&'a str),
}

pub(crate) struct Tree<'a> {
    nodes: BTreeMap<&'a str, Node<'a>>,
    targets: BTreeMap<&'a str, String>,
}

fn is_text_metadata(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pc") || ext.eq_ignore_ascii_case("cmake"))
}

fn link_error(path: &str, reason: &'static str) -> Error {
    Error::ArtifactSymlink {
        path: PathBuf::from(path),
        reason,
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

impl<'a> Tree<'a> {
    fn new(
        files: impl Iterator<Item = &'a str>,
        links: &'a [ArtifactSymlink],
        dirs: &'a [String],
    ) -> Result<Self, Error> {
        let mut nodes = BTreeMap::from([("", Node::Directory)]);
        let mut names = BTreeMap::new();
        for (path, node) in files
            .map(|path| (path, Node::File))
            .chain(
                links
                    .iter()
                    .map(|link| (link.path.as_str(), Node::Link(&link.target))),
            )
            .chain(dirs.iter().map(|path| (path.as_str(), Node::Directory)))
        {
            validate_path(path)?;
            if nodes.insert(path, node).is_some() {
                return Err(Error::ArtifactPath(path.into()));
            }
            if names
                .insert(path.to_lowercase(), path)
                .is_some_and(|prior| prior != path)
            {
                return Err(Error::ArtifactPath(path.into()));
            }
        }
        for path in nodes.keys().copied().collect::<Vec<_>>() {
            let mut dir = parent(path);
            while !dir.is_empty() {
                if names
                    .insert(dir.to_lowercase(), dir)
                    .is_some_and(|prior| prior != dir)
                {
                    return Err(Error::ArtifactPath(path.into()));
                }
                match nodes.entry(dir) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(Node::Directory);
                    }
                    std::collections::btree_map::Entry::Occupied(entry) => {
                        if *entry.get() != Node::Directory {
                            return Err(Error::ArtifactPath(path.into()));
                        }
                        break;
                    }
                }
                dir = parent(dir);
            }
        }
        let mut tree = Self {
            nodes,
            targets: BTreeMap::new(),
        };
        for link in links {
            tree.targets.insert(&link.path, tree.resolve(link)?);
        }
        if !links.is_empty() {
            tree.check_directory_cycles()?;
        }
        Ok(tree)
    }

    pub(crate) fn text_metadata(&self) -> BTreeSet<&'a str> {
        self.nodes
            .iter()
            .filter_map(|(&path, node)| {
                if *node == Node::File && is_text_metadata(path) {
                    Some(path)
                } else if matches!(node, Node::Link(_)) && is_text_metadata(path) {
                    let (target, node) = self.nodes.get_key_value(self.targets[path].as_str())?;
                    (*node == Node::File).then_some(*target)
                } else {
                    None
                }
            })
            .collect()
    }

    fn resolve(&self, link: &ArtifactSymlink) -> Result<String, Error> {
        let error = |reason| link_error(&link.path, reason);
        let mut path = parent(&link.path).to_owned();
        let mut pending = VecDeque::new();
        let mut target = Some(link.target.as_str());
        let mut followed = 0;
        loop {
            if let Some(target) = target.take() {
                followed += 1;
                if followed > 40 {
                    return Err(error("cyclic or too many chained links"));
                }
                if target.is_empty()
                    || target.starts_with('/')
                    || target.contains(['\\', ':', '\0'])
                {
                    return Err(error("target must be a relative portable path"));
                }
                for part in target.rsplit('/') {
                    pending.push_front(part);
                }
            }
            let Some(part) = pending.pop_front() else {
                return Ok(path);
            };
            if self.nodes.get(path.as_str()) != Some(&Node::Directory) {
                return Err(error("target traverses a non-directory"));
            }
            match part {
                "" | "." => {}
                ".." if path.is_empty() => return Err(error("target escapes the artifact")),
                ".." => path.truncate(parent(&path).len()),
                name => {
                    let next = if path.is_empty() {
                        name.into()
                    } else {
                        format!("{path}/{name}")
                    };
                    match self.nodes.get(next.as_str()) {
                        Some(Node::Link(next)) => target = Some(next),
                        Some(_) => path = next,
                        None => return Err(error("target does not exist in the artifact")),
                    }
                }
            }
        }
    }

    fn children(&self) -> BTreeMap<&str, Vec<&str>> {
        let mut children = BTreeMap::<_, Vec<_>>::new();
        for path in self.nodes.keys().copied().filter(|path| !path.is_empty()) {
            children.entry(parent(path)).or_default().push(path);
        }
        children
    }

    fn check_directory_cycles(&self) -> Result<(), Error> {
        let mut incoming: BTreeMap<_, usize> = self
            .nodes
            .iter()
            .filter(|(_, node)| **node == Node::Directory)
            .map(|(&path, _)| (path, usize::from(!path.is_empty())))
            .collect();
        let mut aliases = BTreeMap::<_, Vec<_>>::new();
        for (&link, target) in &self.targets {
            if let Some(count) = incoming.get_mut(target.as_str()) {
                *count += 1;
                aliases
                    .entry(parent(link))
                    .or_default()
                    .push(target.as_str());
            }
        }
        let children = self.children();
        let mut ready = if incoming[""] == 0 { vec![""] } else { vec![] };
        while let Some(dir) = ready.pop() {
            incoming.remove(dir);
            for child in children
                .get(dir)
                .into_iter()
                .flatten()
                .filter(|path| self.nodes[**path] == Node::Directory)
                .chain(aliases.get(dir).into_iter().flatten())
            {
                let count = incoming.get_mut(child).expect("unvisited directory");
                *count -= 1;
                if *count == 0 {
                    ready.push(child);
                }
            }
        }
        if let Some((&link, _)) = self.targets.iter().find(|(link, target)| {
            incoming.contains_key(parent(link)) && incoming.contains_key(target.as_str())
        }) {
            return Err(link_error(link, "cyclic directory links"));
        }
        Ok(())
    }
}

pub struct ArtifactLayout<'a> {
    pub files: BTreeMap<String, &'a ArtifactFile>,
    pub symlinks: &'a [ArtifactSymlink],
    pub directories: Vec<String>,
    pub link_targets: BTreeMap<&'a str, String>,
    pub text_metadata: BTreeSet<&'a str>,
}

impl ArtifactManifest {
    fn tree(&self) -> Result<Tree<'_>, Error> {
        Tree::new(
            self.files.iter().map(|file| file.path.as_str()),
            &self.symlinks,
            &self.directories,
        )
    }

    pub(crate) fn validate(&self) -> Result<(), Error> {
        self.tree()?;
        Ok(())
    }

    /// Resolve copies against the artifact, never against the destination filesystem.
    pub fn layout(&self, copy_links: bool) -> Result<ArtifactLayout<'_>, Error> {
        let tree = self.tree()?;
        let files: BTreeMap<_, _> = self
            .files
            .iter()
            .map(|file| (file.path.clone(), file))
            .collect();
        let mut layout = ArtifactLayout {
            files,
            symlinks: &self.symlinks,
            directories: self.directories.clone(),
            link_targets: BTreeMap::new(),
            text_metadata: tree.text_metadata(),
        };
        if !copy_links {
            layout.link_targets = tree.targets;
            return Ok(layout);
        }
        const MAX_COPY_ENTRIES: usize = 65_536;
        let expansion_limit = || Error::CopyExpansionLimit(MAX_COPY_ENTRIES);
        let mut remaining = MAX_COPY_ENTRIES
            .checked_sub(tree.targets.len())
            .ok_or_else(expansion_limit)?;
        let children = tree.children();
        let mut pending: Vec<_> = tree
            .targets
            .iter()
            .map(|(&alias, target)| (alias.to_owned(), target.as_str()))
            .collect();
        while let Some((dest, source)) = pending.pop() {
            match tree.nodes[source] {
                Node::File => {
                    layout.files.insert(dest, layout.files[source]);
                }
                Node::Link(_) => pending.push((dest, &tree.targets[source])),
                Node::Directory => {
                    if let Some(entries) = children.get(source) {
                        remaining = remaining
                            .checked_sub(entries.len())
                            .ok_or_else(expansion_limit)?;
                        for &child in entries {
                            let name = child.rsplit('/').next().expect("child name");
                            pending.push((format!("{dest}/{name}"), child));
                        }
                    } else {
                        layout.directories.push(dest);
                    }
                }
            }
        }
        layout.symlinks = &[];
        Ok(layout)
    }
}

#[cfg(test)]
mod tests {
    use dorn_core::Digest;

    use super::*;

    #[test]
    fn bounds_copy_expansion_of_acyclic_directory_aliases() {
        let manifest = ArtifactManifest {
            files: vec![ArtifactFile {
                path: "level0/payload".into(),
                digest: Digest::of(b"payload"),
                executable: false,
                needs_relocation: false,
            }],
            symlinks: (1..=16)
                .flat_map(|level| {
                    ["left", "right"].map(|alias| ArtifactSymlink {
                        path: format!("level{level}/{alias}"),
                        target: format!("../level{}", level - 1),
                    })
                })
                .collect(),
            ..ArtifactManifest::default()
        };
        assert_eq!(manifest.layout(false).unwrap().symlinks.len(), 32);
        assert!(matches!(
            manifest.layout(true),
            Err(Error::CopyExpansionLimit(_))
        ));
    }
}
