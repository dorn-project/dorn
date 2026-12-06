use std::io::{Cursor, Write};

use flate2::{Compression, write::GzEncoder};
use tar::{Builder, EntryType, Header};
use zip::{ZipWriter, write::SimpleFileOptions};

use super::*;

fn tar(entries: &[(&str, EntryType, &[u8])]) -> Vec<u8> {
    let mut builder = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for &(path, kind, content) in entries {
        let mut header = Header::new_gnu();
        header.set_entry_type(kind);
        header.set_mode(0o755);
        header.set_mtime(1_620_000_000);
        header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
        let data = if kind.is_symlink() || kind.is_hard_link() {
            header.as_mut_bytes()[157..157 + content.len()].copy_from_slice(content);
            &[][..]
        } else {
            content
        };
        header.set_size(data.len() as u64);
        header.set_cksum();
        builder.append(&header, data).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

fn zip(paths: &[&str]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for path in paths {
        writer.start_file(*path, options).unwrap();
        writer.write_all(b"source").unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn bounds_expanded_tar_stream() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = tar(&[("main.c", EntryType::Regular, b"source")]);
    let mut extraction = Extraction {
        tree: dir.path().into(),
        paths: BTreeMap::new(),
        links: Vec::new(),
    };
    assert!(matches!(
        extraction.tar_with_limit(MultiGzDecoder::new(bytes.as_slice()), 1536),
        Err(Error::ExpandedSize(1536))
    ));
}

#[test]
fn stages_xz_with_the_same_tar_checks() {
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let bytes = tar(&[("wrapper/main.c", EntryType::Regular, b"source")]);
    let mut encoder = liblzma::write::XzEncoder::new(Vec::new(), 1);
    io::copy(&mut MultiGzDecoder::new(bytes.as_slice()), &mut encoder).unwrap();
    let bytes = encoder.finish().unwrap();
    let digest = cas.put_bytes(&bytes).unwrap();
    let dest = dir.path().join("dest");
    stage_source(&cas, &digest, &dest).unwrap();
    assert_eq!(fs::read(dest.join("main.c")).unwrap(), b"source");
    let truncated = cas.put_bytes(&bytes[..bytes.len() - 2]).unwrap();
    assert!(stage_source(&cas, &truncated, &dir.path().join("truncated")).is_err());
}

#[test]
fn stages_bzip2_and_zstd_tar_archives() {
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let bytes = tar(&[("wrapper/main.c", EntryType::Regular, b"source")]);
    let mut bzip = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    io::copy(&mut MultiGzDecoder::new(bytes.as_slice()), &mut bzip).unwrap();
    let zstd = zstd::stream::encode_all(MultiGzDecoder::new(bytes.as_slice()), 1).unwrap();
    let mut pzstd = vec![0x50, 0x2a, 0x4d, 0x18, 4, 0, 0, 0];
    pzstd.extend_from_slice(&(zstd.len() as u32).to_le_bytes());
    pzstd.extend_from_slice(&zstd);
    for (name, archive) in [
        ("bz2", bzip.finish().unwrap()),
        ("zst", zstd),
        ("pzstd", pzstd),
    ] {
        let dest = dir.path().join(name);
        stage_source(&cas, &cas.put_bytes(&archive).unwrap(), &dest).unwrap();
        assert_eq!(fs::read(dest.join("main.c")).unwrap(), b"source");
    }
}

#[test]
fn stages_both_formats_and_strips_only_the_enclosing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let tar = cas
        .put_bytes(&tar(&[
            ("wrapper/src/main.c", EntryType::Regular, b"source"),
            ("wrapper/copy.c", EntryType::Link, b"wrapper/src/main.c"),
        ]))
        .unwrap();
    let zip = cas.put_bytes(&zip(&["src/main.c", "README"])).unwrap();
    for (name, digest) in [("tar", tar), ("zip", zip)] {
        let dest = dir.path().join(name);
        assert_eq!(stage_source(&cas, &digest, &dest).unwrap(), dest);
        assert_eq!(fs::read(dest.join("src/main.c")).unwrap(), b"source");
        assert!(!dest.join("wrapper").exists());
        if name == "tar" {
            assert_eq!(fs::read(dest.join("copy.c")).unwrap(), b"source");
            assert_eq!(
                fs::metadata(dest.join("src/main.c"))
                    .unwrap()
                    .modified()
                    .unwrap(),
                UNIX_EPOCH + Duration::from_secs(1_620_000_000),
            );
        }
        assert!(matches!(
            stage_source(&cas, &digest, &dest),
            Err(Error::DestinationExists(_))
        ));
    }
    let empty = cas.put_bytes(&self::zip(&[])).unwrap();
    let dest = dir.path().join("empty");
    stage_source(&cas, &empty, &dest).unwrap();
    assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
}

#[test]
fn rejects_unsafe_entries_without_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let dest = dir.path().join("dest");
    let mut duplicate_zip = zip(&["file-a", "file-b"]);
    for offset in 0..duplicate_zip.len() - 6 {
        if &duplicate_zip[offset..offset + 6] == b"file-b" {
            duplicate_zip[offset + 5] = b'a';
        }
    }
    let mut symlink_zip = ZipWriter::new(Cursor::new(Vec::new()));
    symlink_zip
        .add_symlink("wrapper/link", "../outside", SimpleFileOptions::default())
        .unwrap();
    let symlink_zip = symlink_zip.finish().unwrap().into_inner();
    let malformed = [
        tar(&[("/escape", EntryType::Regular, b"")]),
        tar(&[("../escape", EntryType::Regular, b"")]),
        tar(&[("src/../../escape", EntryType::Regular, b"")]),
        tar(&[("C:/escape", EntryType::Regular, b"")]),
        tar(&[("wrapper/device", EntryType::Char, b"")]),
        tar(&[
            ("dupe", EntryType::Regular, b""),
            ("dupe", EntryType::Regular, b""),
        ]),
        tar(&[("wrapper/link", EntryType::Symlink, b"../outside")]),
        tar(&[("wrapper/link", EntryType::Link, b"../outside")]),
        zip(&["../escape"]),
        zip(&["C:\\escape"]),
        zip(&["CON.txt"]),
        zip(&["Case/a", "case/b"]),
        symlink_zip,
        duplicate_zip,
    ];
    for (index, bytes) in malformed.iter().enumerate() {
        let digest = cas.put_bytes(bytes).unwrap();
        let result = stage_source(&cas, &digest, &dest);
        assert!(
            matches!(result, Err(Error::Entry(_) | Error::DuplicateZipEntry)),
            "case {index}: {result:?}"
        );
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    let unknown = cas.put_bytes(b"not an archive").unwrap();
    assert!(matches!(
        stage_source(&cas, &unknown, &dest),
        Err(Error::UnsupportedArchive)
    ));
}

#[test]
fn rejects_filesystem_aliased_directories_without_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let nfc = "caf\u{e9}";
    let nfd = "cafe\u{301}";
    let probe = dir.path().join("probe");
    fs::create_dir(&probe).unwrap();
    fs::create_dir(probe.join(nfc)).unwrap();
    let aliases = match fs::create_dir(probe.join(nfd)) {
        Ok(()) => false,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => true,
        Err(error) => panic!("could not test directory normalization: {error}"),
    };
    let digest = cas
        .put_bytes(&tar(&[
            ("wrapper/caf\u{e9}", EntryType::Directory, b""),
            ("wrapper/caf\u{e9}/first", EntryType::Regular, b"first"),
            ("wrapper/cafe\u{301}/second", EntryType::Regular, b"second"),
            ("wrapper/cafe\u{301}", EntryType::Directory, b""),
        ]))
        .unwrap();
    let dest = dir.path().join("dest");
    let result = stage_source(&cas, &digest, &dest);
    if aliases {
        assert!(matches!(result, Err(Error::Io(e)) if e.kind() == io::ErrorKind::AlreadyExists));
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    } else {
        assert_eq!(result.unwrap(), dest);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
        assert_eq!(fs::read(dest.join(nfc).join("first")).unwrap(), b"first");
        assert_eq!(fs::read(dest.join(nfd).join("second")).unwrap(), b"second");
    }
}

#[test]
fn publishing_does_not_replace_an_existing_empty_destination() {
    let dir = tempfile::tempdir().unwrap();
    let staged = dir.path().join("staged");
    let dest = dir.path().join("dest");
    fs::create_dir(&staged).unwrap();
    fs::create_dir(&dest).unwrap();
    assert!(matches!(
        publish(&staged, &dest),
        Err(Error::DestinationExists(_))
    ));
    assert!(staged.is_dir());
    assert!(dest.is_dir());
}

#[cfg(any(unix, windows))]
#[test]
fn keeps_internal_symlinks_after_stripping() {
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let digest = cas
        .put_bytes(&tar(&[
            ("wrapper/lib/source", EntryType::Regular, b"source"),
            ("wrapper/bin/link", EntryType::Symlink, b"../lib/source"),
        ]))
        .unwrap();
    let dest = dir.path().join("dest");
    let result = stage_source(&cas, &digest, &dest);
    #[cfg(windows)]
    if let Err(Error::Symlink(path, error)) = &result {
        assert_eq!(path, "wrapper/bin/link");
        assert!(
            error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(1314),
            "{error}"
        );
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        return;
    }
    assert_eq!(result.unwrap(), dest);
    assert_eq!(
        fs::read_link(dest.join("bin/link")).unwrap(),
        Path::new("../lib/source")
    );
    assert_eq!(fs::read(dest.join("bin/link")).unwrap(), b"source");
}

#[test]
fn selects_build_subdirectory_after_stripping() {
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let digest = cas
        .put_bytes(&tar(&[(
            "wrapper/build/cmake/CMakeLists.txt",
            EntryType::Regular,
            b"project(demo)",
        )]))
        .unwrap();
    let dest = dir.path().join("source");
    let mut sidecars = SourceSidecars {
        strip_components: 1,
        source_subdir: Some("build/cmake/CMakeLists.txt".into()),
        ..Default::default()
    };
    for subdir in ["build/cmake/CMakeLists.txt", "missing", "../cas"] {
        sidecars.source_subdir = Some(subdir.into());
        assert!(matches!(
            stage_source_with(&cas, &digest, &dest, Some(&sidecars)),
            Err(Error::SourceSubdir(_))
        ));
        assert!(!dest.exists());
    }
    sidecars.source_subdir = Some("build/cmake".into());
    let source = stage_source_with(&cas, &digest, &dest, Some(&sidecars)).unwrap();
    assert_eq!(source, dest.join("build/cmake"));
    assert!(source.join("CMakeLists.txt").is_file());
    assert!(!dest.join("CMakeLists.txt").exists());
}

#[test]
fn explicit_strip_counts_and_ordered_patches_leave_cas_untouched() {
    let strip = |strip_components| SourceSidecars {
        strip_components,
        ..SourceSidecars::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(dir.path().join("cas")).unwrap();
    let nested = cas
        .put_bytes(&tar(&[("a/b/src/main.c", EntryType::Regular, b"one\n")]))
        .unwrap();
    let staged =
        stage_source_with(&cas, &nested, &dir.path().join("two"), Some(&strip(2))).unwrap();
    assert_eq!(fs::read(staged.join("src/main.c")).unwrap(), b"one\n");
    let kept = stage_source_with(&cas, &nested, &dir.path().join("zero"), Some(&strip(0))).unwrap();
    assert!(kept.join("a/b/src/main.c").is_file());
    let roots = cas
        .put_bytes(&tar(&[
            ("a/x.c", EntryType::Regular, b""),
            ("b/y.c", EntryType::Regular, b""),
        ]))
        .unwrap();
    assert!(matches!(
        stage_source_with(&cas, &roots, &dir.path().join("roots"), Some(&strip(1))),
        Err(Error::Strip(1))
    ));

    let patch = |from: &str, to: &str| {
        format!("--- a/src/main.c\n+++ b/src/main.c\n@@ -1 +1 @@\n-{from}\n+{to}\n").into_bytes()
    };
    let sidecars = SourceSidecars {
        strip_components: 2,
        source_subdir: None,
        recipe: None,
        patches: vec![patch("one", "two"), patch("two", "three")],
    };
    let patched = stage_source_with(&cas, &nested, &dir.path().join("p"), Some(&sidecars)).unwrap();
    assert_eq!(fs::read(patched.join("src/main.c")).unwrap(), b"three\n");
    assert!(matches!(
        apply_patches(&patched, &[patch("one", "four")]),
        Err(Error::Patch(1, _))
    ));
    fs::write(staged.join("lines"), "x\nb\ny\nb\n").unwrap();
    let interior = b"--- a/lines\n+++ b/lines\n@@ -2 +2 @@\n-b\n+B\n".to_vec();
    apply_patches(&staged, &[interior]).unwrap();
    assert_eq!(fs::read(staged.join("lines")).unwrap(), b"x\nB\ny\nb\n");
    let escape = b"--- /dev/null\n+++ b/../outside.c\n@@ -0,0 +1 @@\n+x\n".to_vec();
    assert!(matches!(
        apply_patches(&staged, &[escape]),
        Err(Error::Patch(1, _))
    ));
    assert!(!dir.path().join("outside.c").exists());
    let archive = File::open(cas.path(&nested)).unwrap();
    assert_eq!(Digest::copy(archive, io::sink()).unwrap(), nested);
}
