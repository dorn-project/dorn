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

#[cfg(unix)]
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
    let dest = stage_source(&cas, &digest, &dir.path().join("dest")).unwrap();
    assert_eq!(
        fs::read_link(dest.join("bin/link")).unwrap(),
        Path::new("../lib/source")
    );
    assert_eq!(fs::read(dest.join("bin/link")).unwrap(), b"source");
}
