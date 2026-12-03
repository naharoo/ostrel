use std::fs;
use std::path::PathBuf;

use super::*;

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ostrel-auth-registry-files-{name}-{}",
        std::process::id()
    ));
    let _ignored = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn expand_lists_the_matching_files_in_path_order() {
    let dir = scratch_dir("expand");
    for name in ["b.yaml", "a.yaml", "notes.txt"] {
        fs::write(dir.join(name), "[]").unwrap();
    }
    fs::create_dir(dir.join("nested.yaml")).unwrap();
    let pattern = format!("{}/*.yaml", dir.display());
    let paths = expand_clients_files(&pattern).unwrap();
    assert_eq!(paths, vec![dir.join("a.yaml"), dir.join("b.yaml")]);
}

#[test]
fn expand_of_a_pattern_without_matches_is_empty() {
    let dir = scratch_dir("empty");
    let pattern = format!("{}/*.yaml", dir.display());
    assert_eq!(
        expand_clients_files(&pattern).unwrap(),
        Vec::<PathBuf>::new()
    );
}

#[test]
fn expand_rejects_an_invalid_pattern() {
    assert_eq!(
        expand_clients_files("/etc/[.yaml").unwrap_err(),
        RegistryFilesError::InvalidPattern {
            pattern: "/etc/[.yaml".to_owned(),
            position: 5,
            reason: "invalid range pattern"
        }
    );
}

#[test]
fn expand_reports_a_path_it_cannot_read() {
    let pattern = "/etc/ostrel/clients/*.yaml";

    let error = collect_files(
        pattern,
        vec![Err((
            PathBuf::from("/etc/ostrel/clients"),
            io::Error::from(io::ErrorKind::PermissionDenied),
        ))]
        .into_iter(),
    )
    .unwrap_err();

    assert_eq!(
        error,
        RegistryFilesError::Unlistable {
            pattern: pattern.to_owned(),
            path: PathBuf::from("/etc/ostrel/clients"),
            kind: io::ErrorKind::PermissionDenied,
        }
    );
}

#[test]
fn read_returns_the_file_text() {
    let dir = scratch_dir("read");
    fs::write(dir.join("a.yaml"), "- id: a\n").unwrap();
    assert_eq!(read_clients_file(&dir.join("a.yaml")).unwrap(), "- id: a\n");
    assert_eq!(
        read_clients_file(&dir.join("missing.yaml"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
}
